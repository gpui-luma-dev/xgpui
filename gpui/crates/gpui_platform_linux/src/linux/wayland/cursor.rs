use crate::linux::Globals;
use crate::linux::{DEFAULT_CURSOR_ICON_NAME, log_cursor_icon_warning};
use anyhow::{Context as _, anyhow};
use gpui_util::ResultExt;

use gpui::{CursorImage, CustomCursor};
use std::io::Write as _;
use std::os::fd::AsFd as _;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_pointer::WlPointer,
    wl_shm::{Format, WlShm},
};
use wayland_client::{Connection, QueueHandle};
use wayland_cursor::{CursorImageBuffer, CursorTheme};

use super::client::WaylandClientStatePtr;

pub(crate) struct Cursor {
    loaded_theme: Option<LoadedTheme>,
    size: u32,
    scaled_size: u32,
    surface: WlSurface,
    shm: WlShm,
    connection: Connection,
    qh: QueueHandle<WaylandClientStatePtr>,
    /// The buffer of the custom cursor last shown, kept while it may still be on screen.
    custom: Option<CustomBuffer>,
}

/// A custom cursor drawn into shared memory for one buffer scale.
struct CustomBuffer {
    cursor: CustomCursor,
    scale: i32,
    buffer: WlBuffer,
    size: (i32, i32),
    hotspot: (i32, i32),
}

impl Drop for CustomBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

pub(crate) struct LoadedTheme {
    theme: CursorTheme,
    name: Option<String>,
    scaled_size: u32,
}

impl Drop for Cursor {
    fn drop(&mut self) {
        self.loaded_theme.take();
        self.surface.destroy();
    }
}

impl Cursor {
    pub fn new(connection: &Connection, globals: &Globals, size: u32) -> Self {
        let mut this = Self {
            loaded_theme: None,
            size,
            scaled_size: size,
            surface: globals.compositor.create_surface(&globals.qh, ()),
            shm: globals.shm.clone(),
            connection: connection.clone(),
            qh: globals.qh.clone(),
            custom: None,
        };
        this.set_theme_internal(None);
        this
    }

    fn set_theme_internal(&mut self, theme_name: Option<String>) {
        if let Some(loaded_theme) = self.loaded_theme.as_ref()
            && loaded_theme.name == theme_name
            && loaded_theme.scaled_size == self.scaled_size
        {
            return;
        }
        let result = if let Some(theme_name) = theme_name.as_ref() {
            CursorTheme::load_from_name(
                &self.connection,
                self.shm.clone(),
                theme_name,
                self.scaled_size,
            )
        } else {
            CursorTheme::load(&self.connection, self.shm.clone(), self.scaled_size)
        };
        if let Some(theme) = result
            .context("Wayland: Failed to load cursor theme")
            .log_err()
        {
            self.loaded_theme = Some(LoadedTheme {
                theme,
                name: theme_name,
                scaled_size: self.scaled_size,
            });
        }
    }

    pub fn set_theme(&mut self, theme_name: String) {
        self.set_theme_internal(Some(theme_name));
    }

    fn set_scaled_size(&mut self, scaled_size: u32) {
        self.scaled_size = scaled_size;
        let theme_name = self
            .loaded_theme
            .as_ref()
            .and_then(|loaded_theme| loaded_theme.name.clone());
        self.set_theme_internal(theme_name);
    }

    pub fn set_size(&mut self, size: u32) {
        self.size = size;
        self.set_scaled_size(size);
    }

    pub fn available_icon_name(&mut self, names: &[&'static str]) -> Option<&'static str> {
        let theme = &mut self.loaded_theme.as_mut()?.theme;
        names
            .iter()
            .copied()
            .find(|name| theme.get_cursor(name).is_some())
    }

    pub fn set_icon(
        &mut self,
        wl_pointer: &WlPointer,
        serial_id: u32,
        cursor_icon_names: &[&str],
        scale: i32,
    ) {
        self.set_scaled_size(self.size * scale as u32);

        let Some(loaded_theme) = &mut self.loaded_theme else {
            log::warn!("Wayland: Unable to load cursor themes");
            return;
        };
        let theme = &mut loaded_theme.theme;

        let buffer: &CursorImageBuffer;
        'outer: {
            for cursor_icon_name in cursor_icon_names {
                if let Some(cursor) = theme.get_cursor(cursor_icon_name) {
                    buffer = &cursor[0];
                    break 'outer;
                }
            }

            if let Some(cursor) = theme.get_cursor(DEFAULT_CURSOR_ICON_NAME) {
                buffer = &cursor[0];
                log_cursor_icon_warning(anyhow!(
                    "wayland: Unable to get cursor icon {:?}. \
                    Using default cursor icon: '{}'",
                    cursor_icon_names,
                    DEFAULT_CURSOR_ICON_NAME
                ));
            } else {
                log_cursor_icon_warning(anyhow!(
                    "wayland: Unable to fallback on default cursor icon '{}' for theme '{}'",
                    DEFAULT_CURSOR_ICON_NAME,
                    loaded_theme.name.as_deref().unwrap_or("default")
                ));
                return;
            }
        }

        let (width, height) = buffer.dimensions();
        let (hot_x, hot_y) = buffer.hotspot();

        self.surface.set_buffer_scale(scale);

        wl_pointer.set_cursor(
            serial_id,
            Some(&self.surface),
            hot_x as i32 / scale,
            hot_y as i32 / scale,
        );

        self.surface.attach(Some(buffer), 0, 0);
        self.surface.damage(0, 0, width as i32, height as i32);
        self.surface.commit();
    }

    /// Shows `image` as the pointer's cursor at `scale`, drawing it into shared memory the
    /// first time it is shown at that scale.
    pub fn set_image(
        &mut self,
        wl_pointer: &WlPointer,
        serial_id: u32,
        cursor: CustomCursor,
        image: &CursorImage,
        scale: i32,
    ) {
        let scale = scale.max(1);
        if self
            .custom
            .as_ref()
            .is_none_or(|custom| custom.cursor != cursor || custom.scale != scale)
        {
            match self.draw(cursor, image, scale) {
                Ok(custom) => self.custom = Some(custom),
                Err(error) => {
                    log::warn!(
                        "wayland: custom cursor {} could not be drawn: {error:#}",
                        cursor.id()
                    );
                    self.set_icon(wl_pointer, serial_id, &[DEFAULT_CURSOR_ICON_NAME], scale);
                    return;
                }
            }
        }
        let Some(custom) = &self.custom else { return };
        self.surface.set_buffer_scale(scale);
        wl_pointer.set_cursor(
            serial_id,
            Some(&self.surface),
            custom.hotspot.0 / scale,
            custom.hotspot.1 / scale,
        );
        self.surface.attach(Some(&custom.buffer), 0, 0);
        self.surface.damage(0, 0, custom.size.0, custom.size.1);
        self.surface.commit();
    }

    /// A buffer of `image` at `scale`, padded with clear pixels to a multiple of the scale as
    /// a scaled buffer must be, in a file unlinked as soon as it is shared.
    fn draw(
        &self,
        cursor: CustomCursor,
        image: &CursorImage,
        scale: i32,
    ) -> anyhow::Result<CustomBuffer> {
        let (bitmap, hotspot) = image.for_scale(scale as f32);
        let (width, height) = (bitmap.size().width.0, bitmap.size().height.0);
        let pad = |length: i32| (length + scale - 1) / scale * scale;
        let (padded_width, padded_height) = (pad(width), pad(height));
        let stride = padded_width * 4;
        let bgra = bitmap.premultiplied_bgra();
        let mut pixels = vec![0u8; (stride * padded_height) as usize];
        for (row, source) in bgra.chunks_exact(width as usize * 4).enumerate() {
            let start = row * stride as usize;
            pixels[start..start + source.len()].copy_from_slice(source);
        }

        let directory = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let path = directory.join(format!(
            "gpui-cursor-{}-{}-{scale}",
            std::process::id(),
            cursor.id()
        ));
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .with_context(|| format!("can't create {}", path.display()))?;
        std::fs::remove_file(&path).ok();
        file.write_all(&pixels)
            .context("can't write the cursor's pixels")?;

        let pool = self
            .shm
            .create_pool(file.as_fd(), pixels.len() as i32, &self.qh, ());
        let buffer = pool.create_buffer(
            0,
            padded_width,
            padded_height,
            stride,
            Format::Argb8888,
            &self.qh,
            (),
        );
        pool.destroy();
        Ok(CustomBuffer {
            cursor,
            scale,
            buffer,
            size: (padded_width, padded_height),
            hotspot: (hotspot.x.0, hotspot.y.0),
        })
    }
}

//! Native file drags that leave a window.

use anyhow::{Context as _, Result};
use gpui::FileDragPaths;
use windows::{
    Win32::{
        System::Com::IDataObject,
        UI::Shell::{
            BHID_DataObject, Common::ITEMIDLIST, ILCreateFromPathW, ILFree,
            SHCreateShellItemArrayFromIDLists,
        },
    },
    core::HSTRING,
};

struct ItemIdList(*mut ITEMIDLIST);

impl Drop for ItemIdList {
    fn drop(&mut self) {
        // SAFETY: The list came from `ILCreateFromPathW` and is freed once.
        unsafe { ILFree(Some(self.0)) };
    }
}

/// The shell's data object for `paths`, which offers them as `CF_HDROP` among
/// other formats. Paths that don't exist are left out.
pub(crate) fn file_data_object(paths: &FileDragPaths) -> Result<IDataObject> {
    let items = paths
        .entries()
        .iter()
        .filter_map(|(path, _)| {
            let path = std::path::absolute(path).ok()?;
            let path = HSTRING::from(dunce::simplified(&path));
            // SAFETY: `path` is a null-terminated string.
            let item = unsafe { ILCreateFromPathW(&path) };
            (!item.is_null()).then(|| ItemIdList(item))
        })
        .collect::<Vec<_>>();
    anyhow::ensure!(!items.is_empty(), "none of the dragged files exist");
    let pointers = items
        .iter()
        .map(|item| item.0.cast_const())
        .collect::<Vec<_>>();
    // SAFETY: `items` keeps every list alive until the array has copied them.
    unsafe {
        SHCreateShellItemArrayFromIDLists(&pointers)
            .context("unable to list the dragged files")?
            .BindToHandler(None, &BHID_DataObject)
            .context("unable to create the dragged data")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        Foundation::S_OK,
        System::{
            Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL},
            Ole::{CF_HDROP, OleInitialize},
        },
    };

    #[test]
    fn offers_existing_files_as_a_file_drop() {
        // SAFETY: Initializes OLE for this test thread.
        unsafe { OleInitialize(None) }.unwrap();
        let file = std::env::current_exe().unwrap();
        let data = file_data_object(&FileDragPaths::new([(file, false)])).unwrap();
        let format = FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as _,
        };
        // SAFETY: `format` is a valid format description.
        assert_eq!(unsafe { data.QueryGetData(&format) }, S_OK);
    }

    #[test]
    fn declines_paths_that_do_not_exist() {
        let missing = std::env::temp_dir().join("xgpui-missing-drag-file");
        assert!(file_data_object(&FileDragPaths::new([(missing, false)])).is_err());
        assert!(file_data_object(&FileDragPaths::default()).is_err());
    }
}

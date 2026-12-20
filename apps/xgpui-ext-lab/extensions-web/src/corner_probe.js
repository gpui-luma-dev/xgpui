// Only the opt-in probe page instruments the renderer. Observe the API calls
// made by wgpu, including offscreen targets. Leave the ordinary demo untouched.
const restore = [];
let report, backend, previousTarget, frames = [], failures = [];
let draws = [], passes = 0, target;

function observe(type, method, record) {
    if (!type) return;
    const original = type.prototype[method];
    type.prototype[method] = function (...args) {
        const result = original.apply(this, args);
        record(...args);
        return result;
    };
    restore.push(() => { type.prototype[method] = original; });
}

export function install() {
    // Make the complete grid render even in a narrow browser side panel.
    const style = document.createElement("style");
    style.textContent = "body.demo-running > canvas { flex:none; width:960px !important; height:640px !important; }";
    document.head.append(style);
    report = document.createElement("pre");
    report.style.cssText = "position:fixed;top:12px;left:12px;background:#101828f5;color:white;padding:16px;max-height:85vh;max-width:calc(100vw - 56px);font:12px/1.6 monospace;overflow:auto;z-index:50";
    report.textContent = "Recording corner draws…";
    document.body.append(report);
    observe(window.GPUCommandEncoder, "beginRenderPass", () => { passes++; });
    for (const method of ["draw", "drawIndexed"]) {
        observe(window.GPURenderPassEncoder, method, (_, instances = 1) => {
            backend = "WebGPU";
            draws.push(instances);
        });
    }
    // WebGL has no render pass object. Count consecutive runs drawing into
    // one framebuffer and report them separately from WebGPU passes.
    const gl = window.WebGL2RenderingContext;
    observe(gl, "bindFramebuffer", (kind, buffer) => {
        if (kind !== gl.READ_FRAMEBUFFER) target = buffer;
    });
    // wgpu can reattach several textures to the very same framebuffer.
    const colors = new WeakMap();
    function attach(kind, point, _, resource) {
        if (kind !== gl.READ_FRAMEBUFFER && target && point === gl.COLOR_ATTACHMENT0) {
            colors.set(target, resource);
        }
    }
    observe(gl, "framebufferTexture2D", attach);
    observe(gl, "framebufferRenderbuffer", attach);
    function draw(instances) {
        backend = "WebGL2";
        const color = colors.get(target) ?? target;
        if (!draws.length || previousTarget !== color) passes++;
        previousTarget = color;
        draws.push(instances);
    }
    observe(gl, "drawArrays", () => draw(1));
    observe(gl, "drawElements", () => draw(1));
    observe(gl, "drawArraysInstanced", (_, first, vertices, n) => draw(n));
    observe(gl, "drawElementsInstanced", (_, count, type, offset, n) => draw(n));
}

export function sample(name, count) {
    if (!draws.length) {
        passes = 0;
        return false;
    }
    frames.push({ draws, passes });
    draws = [];
    passes = 0;
    if (frames.length < 4) return false;
    const first = frames[0], last = frames.at(-1);
    if (name === "Native") {
        const unit = backend === "WebGPU" ? "render passes" : "framebuffer runs";
        report.textContent = backend + " • " + count + " tiles • draws / " + unit + "\nCase           First     Warm      Largest batch\n";
    }
    const pair = f => (f.draws.length + "/" + f.passes).padEnd(10);
    report.textContent += name.padEnd(15) + pair(first) + pair(last) + Math.max(...last.draws) + "\n";
    if (["Native", "Painted", "Smooth(0.0)"].includes(name) &&
        (last.draws.length !== 1 || last.passes !== 1 || last.draws[0] !== count + 1)) {
        failures.push(name + " batching");
    }
    const expected = {"Smooth(0.6)": count, "Smooth(1.0)": count, Mixed: count, Brush: count, Border: 2 * count}[name];
    if (expected && (last.draws.filter(n => n === expected).length !== 1 || last.draws.length !== 2 || last.passes !== 1)) {
        failures.push(name + " batching");
    }
    if (name === "Media" && !(first.draws.length > last.draws.length && first.passes > last.passes && last.passes === 1 && last.draws.length === count + 1)) {
        failures.push("media mask reuse");
    }
    frames = [];
    return true;
}

export function finish() {
    for (const reset of restore) reset();
    report.textContent += failures.length ? "FAIL • " + failures.join(", ") : "PASS • batching and media mask reuse";
}

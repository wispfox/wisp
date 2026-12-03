//! Things that differ per operating system, one implementation each.

/// The environment variable wgpu (and iced) read for which graphics APIs to
/// use.
const BACKEND_VAR: &str = "WGPU_BACKEND";

/// Sets up graphics before iced starts. Call it first thing in `main`,
/// before any other threads exist.
pub fn prepare_graphics() {
    if std::env::var_os(BACKEND_VAR).is_some() {
        // The user's own choice wins.
        return;
    }
    if let Some(backends) = default_backends() {
        std::env::set_var(BACKEND_VAR, backends);
    }
}

/// Windows: Vulkan and DX12 only. iced otherwise also sets up OpenGL on the
/// same window, and AMD's OpenGL driver crashes doing that on laptops with
/// an AMD and an NVIDIA GPU (#11). Every Windows 10+ machine has DX12, and
/// iced falls back to its software renderer if neither works.
#[cfg(target_os = "windows")]
fn default_backends() -> Option<&'static str> {
    Some("vulkan,dx12")
}

/// Linux: iced's default (all backends). OpenGL through Mesa is the useful
/// fallback for GPUs without Vulkan.
#[cfg(not(target_os = "windows"))]
fn default_backends() -> Option<&'static str> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "windows")]
    fn windows_leaves_opengl_out() {
        let backends = default_backends().unwrap();
        assert!(!backends.contains("gl"));
        assert!(backends.contains("dx12"));
    }
}

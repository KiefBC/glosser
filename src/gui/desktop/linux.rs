use anyhow::{bail, ensure, Context};
use std::env;
use wayland_client::{
    globals::{registry_queue_init, Global, GlobalListContents},
    protocol::wl_registry::{Event, WlRegistry},
    Connection, Dispatch, QueueHandle,
};

// GPUI 0.2 binds these globals unconditionally, including xdg_wm_base v2.
// Some WSLg releases only advertise v1, even when X11 is also available.
fn check_globals(globals: &[Global]) -> anyhow::Result<()> {
    for (interface, minimum) in [
        ("xdg_wm_base", 2),
        ("wl_compositor", 3),
        ("wl_seat", 1),
        ("wl_shm", 1),
    ] {
        ensure!(
            globals
                .iter()
                .any(|g| g.interface == interface && g.version >= minimum),
            "Wayland requires {interface} version {minimum} or later"
        );
    }
    Ok(())
}

struct Probe;

impl Dispatch<WlRegistry, GlobalListContents> for Probe {
    // Only the initial registry snapshot is needed.
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

fn check_wayland() -> anyhow::Result<()> {
    let connection = Connection::connect_to_env().context("Could not connect to Wayland")?;
    let (globals, _queue) = registry_queue_init::<Probe>(&connection)?;
    globals.contents().with_list(check_globals)
}

pub(crate) fn prepare_display() -> anyhow::Result<()> {
    match gpui::guess_compositor() {
        "Headless" => bail!("Start Glosser from an X11 or Wayland desktop session."),
        // A pre-opened socket belongs to GPUI and can only be consumed once.
        "Wayland" if env::var_os("WAYLAND_SOCKET").is_none() => {
            if let Err(error) = check_wayland() {
                if env::var_os("DISPLAY").is_none_or(|display| display.is_empty()) {
                    return Err(error.context("No X11 fallback display is available"));
                }
                // Select GPUI's X11 backend before it starts any worker threads.
                env::remove_var("WAYLAND_DISPLAY");
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wslg_shell_v1_requires_fallback_but_native_wayland_v2_works() {
        let mut globals =
            ["xdg_wm_base", "wl_compositor", "wl_seat", "wl_shm"].map(|interface| Global {
                name: 1,
                interface: interface.into(),
                version: 4,
            });
        globals[0].version = 1;
        assert!(check_globals(&globals).is_err());
        globals[0].version = 2;
        check_globals(&globals).unwrap();
        assert!(check_globals(&globals[..3]).is_err());
    }
}

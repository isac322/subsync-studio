use gpui::{px, size, App, Bounds, Window, WindowBounds};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const ID: &str = "com.bhyoo.SubsyncStudio";
pub const NAME: &str = "Subsync Studio";
#[derive(Default)]
pub struct Launch {
    pub paths: Vec<PathBuf>,
    pub picker: bool,
    pub settings: bool,
}
impl Launch {
    pub fn parse() -> Option<Self> {
        let mut launch = Self::default();
        let mut flags = true;
        for arg in std::env::args_os().skip(1) {
            match arg.to_str().filter(|_| flags) {
                Some("--") => flags = false,
                Some("--version" | "-V") => {
                    println!("{NAME} {}", env!("CARGO_PKG_VERSION"));
                    return None;
                }
                Some("--help" | "-h") => {
                    println!("{NAME}\nsubsync-studio [--open | --settings] [--] [FILE.mkv FILE.srt ...]\n  --open       Open the system file chooser\n  --settings   Show preferences\n  --version    Show version");
                    return None;
                }
                Some("--open") => launch.picker = true,
                Some("--settings") => launch.settings = true,
                Some(value) if value.starts_with('-') => {
                    eprintln!("Unknown option {value}. Use --help for options.");
                    std::process::exit(2);
                }
                _ => launch
                    .paths
                    .push(std::path::absolute(&arg).unwrap_or_else(|_| arg.into())),
            }
        }
        Some(launch)
    }
}

#[derive(Serialize, Deserialize)]
struct Geometry {
    width: f32,
    height: f32,
    maximized: bool,
}
fn state_file() -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("com", "bhyoo", "subsync-studio")?;
    Some(
        dirs.state_dir()
            .unwrap_or(dirs.data_local_dir())
            .join("window.json"),
    )
}
pub fn bounds(cx: &App) -> WindowBounds {
    let saved = state_file()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Geometry {
            width: 1190.,
            height: 810.,
            maximized: false,
        });
    let mut dimensions = size(px(saved.width.max(900.)), px(saved.height.max(620.)));
    if let Some(display) = cx.primary_display() {
        let screen = display.bounds().size;
        dimensions.width = dimensions.width.min(screen.width);
        dimensions.height = dimensions
            .height
            .min((screen.height - px(90.)).max(px(620.)));
    }
    let bounds = Bounds::centered(None, dimensions, cx);
    if saved.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}
pub fn remember(window: &Window) {
    let Some(file) = state_file() else { return };
    let dimensions = window.window_bounds().get_bounds().size;
    let state = Geometry {
        width: dimensions.width.into(),
        height: dimensions.height.into(),
        maximized: window.is_maximized(),
    };
    if let Some(dir) = file.parent() {
        if let Err(err) = std::fs::create_dir_all(dir)
            .and_then(|_| std::fs::write(&file, serde_json::to_vec(&state)?))
        {
            eprintln!("Window state: {err}");
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{
        collections::HashMap,
        os::unix::ffi::{OsStrExt, OsStringExt},
        sync::mpsc::{self, Receiver, Sender},
        time::Duration,
    };
    use zbus::{blocking::Connection, zvariant::Value};
    const PATH: &str = "/com/bhyoo/SubsyncStudio";
    struct Instance(Sender<Launch>);
    #[zbus::interface(name = "com.bhyoo.SubsyncStudio")]
    impl Instance {
        fn activate(
            &self,
            paths: Vec<Vec<u8>>,
            picker: bool,
            settings: bool,
        ) -> zbus::fdo::Result<()> {
            let paths = paths
                .into_iter()
                .map(|b| PathBuf::from(std::ffi::OsString::from_vec(b)))
                .collect();
            self.0
                .send(Launch {
                    paths,
                    picker,
                    settings,
                })
                .map_err(|_| zbus::fdo::Error::Failed("Window closed".into()))
        }
    }
    pub struct Session {
        connection: Connection,
        requests: Receiver<Launch>,
        last: Option<(usize, usize)>,
    }
    impl Session {
        pub fn connect(launch: &Launch) -> zbus::Result<Option<Self>> {
            let (tx, requests) = mpsc::channel();
            let connection = zbus::blocking::connection::Builder::session()?
                .method_timeout(Duration::from_secs(3))
                .serve_at(PATH, Instance(tx))?
                .build()?;
            // zbus defaults allow a new process to replace the current owner.
            match connection
                .request_name_with_flags(ID, zbus::fdo::RequestNameFlags::DoNotQueue.into())
            {
                Ok(_) => Ok(Some(Self {
                    connection,
                    requests,
                    last: None,
                })),
                Err(zbus::Error::NameTaken) => {
                    let paths: Vec<_> = launch
                        .paths
                        .iter()
                        .map(|p| p.as_os_str().as_bytes())
                        .collect();
                    connection.call_method(
                        Some(ID),
                        PATH,
                        Some(ID),
                        "Activate",
                        &(paths, launch.picker, launch.settings),
                    )?;
                    Ok(None)
                }
                Err(e) => Err(e),
            }
        }
        pub fn next(&self) -> Option<Launch> {
            self.requests.try_recv().ok()
        }
        pub fn update(&mut self, active: usize, percent: usize, notice: Option<&'static str>) {
            if self.last == Some((active, percent)) && notice.is_none() {
                return;
            }
            self.last = Some((active, percent));
            let conn = self.connection.inner().clone();
            self.connection
                .inner()
                .executor()
                .spawn(
                    async move {
                        let properties = HashMap::from([
                            ("progress-visible", Value::from(active > 0)),
                            ("progress", Value::from(percent as f64 / 100.)),
                            ("count-visible", Value::from(active > 1)),
                            ("count", Value::from(active as i64)),
                        ]);
                        let _ = conn
                            .emit_signal(
                                None::<&str>,
                                PATH,
                                "com.canonical.Unity.LauncherEntry",
                                "Update",
                                &("application://com.bhyoo.SubsyncStudio.desktop", properties),
                            )
                            .await;
                        if let Some(body) = notice {
                            let hints = HashMap::from([("desktop-entry", Value::from(ID))]);
                            let _ = conn
                                .call_method(
                                    Some("org.freedesktop.Notifications"),
                                    "/org/freedesktop/Notifications",
                                    Some("org.freedesktop.Notifications"),
                                    "Notify",
                                    &(
                                        NAME,
                                        0u32,
                                        ID,
                                        NAME,
                                        body,
                                        Vec::<String>::new(),
                                        hints,
                                        5000i32,
                                    ),
                                )
                                .await;
                        }
                    },
                    "desktop-status",
                )
                .detach();
        }
    }
}
#[cfg(target_os = "linux")]
pub use linux::Session;

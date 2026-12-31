use crate::app_state::{AppSnapshot, AppState, IconColor};
use crate::controller::Controller;
use crate::error::{AppError, AppResult};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Runtime};

const TRAY_ID: &str = "masami-tray";

pub fn create<R: Runtime>(app: &AppHandle<R>, snapshot: &AppSnapshot) -> AppResult<()> {
    let menu = menu_for(app, snapshot, "auto")?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon(snapshot.state))
        .tooltip("masami")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let controller = app.state::<std::sync::Arc<Controller>>();
            match event.id().as_ref() {
                "record" => {
                    let app = app.clone();
                    let controller = controller.inner().clone();
                    tauri::async_runtime::spawn(async move {
                        let snapshot = controller.snapshot();
                        if snapshot.is_ok_and(|value| value.state == AppState::Recording) {
                            let _ = controller.stop_recording(app).await;
                        } else {
                            if controller.start_recording(app.clone()).await.is_err() {
                                show_settings(&app);
                            }
                        }
                    });
                }
                "recovery" => show_settings(app),
                "settings" => show_settings(app),
                "error" => show_settings(app),
                "quit" => {
                    let app = app.clone();
                    let controller = controller.inner().clone();
                    tauri::async_runtime::spawn(async move {
                        controller.graceful_quit(app).await;
                    });
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            let app = tray.app_handle();
            #[cfg(not(target_os = "linux"))]
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                show_settings(app);
            }
            #[cfg(target_os = "linux")]
            let _ = (app, event);
        })
        .build(app)
        .map_err(|_| AppError::new("trayUnavailable"))?;
    Ok(())
}

pub fn update_menu<R: Runtime>(
    app: &AppHandle<R>,
    snapshot: &AppSnapshot,
    locale: String,
) -> AppResult<()> {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return Ok(());
    };
    let menu = menu_for(app, snapshot, &locale)?;
    tray.set_menu(Some(menu))
        .map_err(|_| AppError::new("trayUpdateFailed"))?;
    tray.set_icon(Some(icon(snapshot.state)))
        .map_err(|_| AppError::new("trayUpdateFailed"))
}

fn menu_for<R: Runtime>(
    app: &AppHandle<R>,
    snapshot: &AppSnapshot,
    locale: &str,
) -> AppResult<Menu<R>> {
    let labels = labels(locale);
    let action = match snapshot.state {
        AppState::Idle if snapshot.setup_complete => {
            MenuItem::with_id(app, "record", labels.start, true, None::<&str>)
        }
        AppState::Idle => MenuItem::with_id(app, "record", labels.setup, true, None::<&str>),
        AppState::Recording => MenuItem::with_id(app, "record", labels.stop, true, None::<&str>),
        AppState::Starting => {
            MenuItem::with_id(app, "record", labels.starting, false, None::<&str>)
        }
        AppState::Stopping => {
            MenuItem::with_id(app, "record", labels.stopping, false, None::<&str>)
        }
        AppState::PreparingModel => {
            MenuItem::with_id(app, "record", labels.preparing, false, None::<&str>)
        }
        AppState::Processing => {
            MenuItem::with_id(app, "record", labels.processing, false, None::<&str>)
        }
        AppState::RecoveryPending => {
            MenuItem::with_id(app, "recovery", labels.recovery, true, None::<&str>)
        }
        AppState::Error => MenuItem::with_id(app, "error", labels.error, true, None::<&str>),
    }
    .map_err(|_| AppError::new("trayUnavailable"))?;
    let settings = MenuItem::with_id(app, "settings", labels.settings, true, None::<&str>)
        .map_err(|_| AppError::new("trayUnavailable"))?;
    let separator =
        PredefinedMenuItem::separator(app).map_err(|_| AppError::new("trayUnavailable"))?;
    let quit = MenuItem::with_id(app, "quit", labels.quit, true, None::<&str>)
        .map_err(|_| AppError::new("trayUnavailable"))?;
    Menu::with_items(app, &[&action, &settings, &separator, &quit])
        .map_err(|_| AppError::new("trayUnavailable"))
}

pub fn show_settings<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn icon(state: AppState) -> Image<'static> {
    let (red, green, blue) = match crate::app_state::icon_color(state) {
        IconColor::Blue => (47, 122, 212),
        IconColor::Red => (214, 47, 58),
        IconColor::Yellow => (215, 173, 40),
        IconColor::Violet => (123, 79, 184),
    };
    const SIZE: u32 = 64;
    let mut rgba = vec![0_u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as i64 - (SIZE / 2) as i64;
            let dy = y as i64 - (SIZE / 2) as i64;
            let distance = (dx * dx + dy * dy) as f64;
            let index = ((y * SIZE + x) * 4) as usize;
            if distance <= 23.0_f64.powi(2) {
                rgba[index] = red;
                rgba[index + 1] = green;
                rgba[index + 2] = blue;
                rgba[index + 3] = 255;
            }
        }
    }
    Image::new_owned(rgba, SIZE, SIZE)
}

struct Labels {
    start: &'static str,
    setup: &'static str,
    stop: &'static str,
    starting: &'static str,
    stopping: &'static str,
    preparing: &'static str,
    processing: &'static str,
    recovery: &'static str,
    error: &'static str,
    settings: &'static str,
    quit: &'static str,
}

fn labels(locale: &str) -> Labels {
    match locale {
        "fi-FI" => Labels {
            start: "Aloita kuuntelu",
            setup: "Viimeistele puheasetukset",
            stop: "Lopeta kuuntelu",
            starting: "Käynnistetään…",
            stopping: "Pysäytetään…",
            preparing: "Valmistellaan mallia…",
            processing: "Käsitellään…",
            recovery: "Jatka tai hylkää tallenne",
            error: "Tarkista virhe",
            settings: "Asetukset",
            quit: "Lopeta masami",
        },
        "fr-FR" => Labels {
            start: "Commencer l’écoute",
            setup: "Terminer la configuration vocale",
            stop: "Arrêter l’écoute",
            starting: "Démarrage…",
            stopping: "Arrêt…",
            preparing: "Préparation du modèle…",
            processing: "Traitement…",
            recovery: "Reprendre ou supprimer l’enregistrement",
            error: "Examiner l’erreur",
            settings: "Configuration",
            quit: "Quitter masami",
        },
        "pt-BR" => Labels {
            start: "Iniciar escuta",
            setup: "Concluir a configuração de voz",
            stop: "Parar escuta",
            starting: "Iniciando…",
            stopping: "Parando…",
            preparing: "Preparando o modelo…",
            processing: "Processando…",
            recovery: "Retomar ou descartar gravação",
            error: "Revisar erro",
            settings: "Configuração",
            quit: "Sair do masami",
        },
        _ => Labels {
            start: "Start Listening",
            setup: "Finish Speech Setup",
            stop: "Stop Listening",
            starting: "Starting…",
            stopping: "Stopping…",
            preparing: "Preparing model…",
            processing: "Processing…",
            recovery: "Resume or Discard Recording",
            error: "Review Error",
            settings: "Settings",
            quit: "Quit masami",
        },
    }
}

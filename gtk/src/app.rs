//! Application start: open the configured repository or show the welcome/create/clone/open flow,
//! seed a test repository from JSON when explicitly asked, apply appearance, and start the sync
//! worker.

use std::sync::Arc;

use adw::prelude::*;
use gtk::prelude::*;
use gtk::{gio, glib};
use libadwaita as adw;

use openboard_core::{ImportMode, ProjectStore};

use crate::config::Config;
use crate::dialogs;
use crate::window::Window;

pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id("io.openboard.OpenBoard")
        .build();
    app.connect_startup(|_| load_css());
    app.connect_activate(launch);
    install_actions(&app);
    app.run()
}

fn install_actions(app: &adw::Application) {
    let section = gio::SimpleAction::new("section", Some(glib::VariantTy::STRING));
    section.connect_activate(|_, parameter| {
        let Some(name) = parameter.and_then(|value| value.get::<String>()) else {
            return;
        };
        crate::window::with_current(|window| {
            let section = match name.as_str() {
                "board" => crate::window::Section::Board,
                "modules" => crate::window::Section::Modules,
                "labels" => crate::window::Section::Labels,
                _ => crate::window::Section::Overview,
            };
            window.set_section(section);
        });
    });
    app.add_action(&section);
    let project = gio::SimpleAction::new("project", Some(glib::VariantTy::STRING));
    project.connect_activate(|_, parameter| {
        let Some(name) = parameter.and_then(|value| value.get::<String>()) else {
            return;
        };
        crate::window::with_current(|window| window.select_project_named(&name));
    });
    app.add_action(&project);
    let task = gio::SimpleAction::new("task", Some(glib::VariantTy::STRING));
    task.connect_activate(|_, parameter| {
        let Some(id) = parameter.and_then(|value| value.get::<String>()) else {
            return;
        };
        crate::window::with_current(|window| window.open_task_id(&id));
    });
    app.add_action(&task);
    let list = gio::SimpleAction::new("list", None);
    list.connect_activate(|_, _| {
        crate::window::with_current(|window| {
            let next = !window.list_mode.get();
            window.set_list_mode(next);
        });
    });
    app.add_action(&list);
    let search = gio::SimpleAction::new("search", Some(glib::VariantTy::STRING));
    search.connect_activate(|_, parameter| {
        let query = parameter.and_then(|value| value.get::<String>());
        crate::window::with_current(|window| dialogs::search_with(window, query));
    });
    app.add_action(&search);
    let settings = gio::SimpleAction::new("settings", None);
    settings.connect_activate(|_, _| crate::window::with_current(dialogs::settings));
    app.add_action(&settings);
    let new_task = gio::SimpleAction::new("new-task", None);
    new_task.connect_activate(|_, _| {
        crate::window::with_current(|window| dialogs::new_task(window, None))
    });
    app.add_action(&new_task);
    let new_project = gio::SimpleAction::new("new-project", None);
    new_project.connect_activate(|_, _| crate::window::with_current(dialogs::new_project));
    app.add_action(&new_project);
    let sync = gio::SimpleAction::new("sync", None);
    sync.connect_activate(|_, _| crate::window::with_current(|window| window.sync_in_background()));
    app.add_action(&sync);
    let appearance = gio::SimpleAction::new("appearance", Some(glib::VariantTy::STRING));
    appearance.connect_activate(|_, parameter| {
        let Some(value) = parameter.and_then(|value| value.get::<String>()) else {
            return;
        };
        if !matches!(value.as_str(), "light" | "dark" | "system") {
            return;
        }
        crate::window::with_current(|window| {
            {
                let mut config = window.config.borrow_mut();
                config.appearance = value.clone();
                let _ = config.save();
            }
            apply_appearance(&window.config.borrow());
        });
    });
    app.add_action(&appearance);
    let preview = gio::SimpleAction::new("preview", None);
    preview.connect_activate(|_, _| {
        crate::window::with_current(|window| {
            if let Some(button) = window.preview_button.borrow().clone() {
                button.set_active(true);
            }
        });
    });
    app.add_action(&preview);
    let inspector_tab = gio::SimpleAction::new("inspector-tab", Some(glib::VariantTy::STRING));
    inspector_tab.connect_activate(|_, parameter| {
        let Some(tab) = parameter.and_then(|value| value.get::<String>()) else {
            return;
        };
        crate::window::with_current(|window| {
            if let Some(stack) = window.inspector_stack.borrow().clone() {
                if tab == "history" {
                    stack.set_visible_child_name("history");
                } else {
                    stack.set_visible_child_name("details");
                }
            }
        });
    });
    app.add_action(&inspector_tab);
    let quit = gio::SimpleAction::new("quit", None);
    quit.connect_activate(|_, _| crate::window::with_current(|window| window.window.close()));
    app.add_action(&quit);
}

fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_data(include_str!("style.css"));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn apply_appearance(config: &Config) {
    let manager = adw::StyleManager::default();
    match config.appearance.as_str() {
        "light" => manager.set_color_scheme(adw::ColorScheme::ForceLight),
        "dark" => manager.set_color_scheme(adw::ColorScheme::ForceDark),
        _ => manager.set_color_scheme(adw::ColorScheme::Default),
    }
}

fn launch(app: &adw::Application) {
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }
    let config = Config::load();
    apply_appearance(&config);
    let repo = std::env::var("OPENBOARD_REPO")
        .ok()
        .filter(|path| !path.trim().is_empty())
        .or_else(|| config.repo.clone())
        .unwrap_or_else(Config::suggested_repo);
    match ProjectStore::open(repo.clone()) {
        Ok(store) => {
            if !seed_from_environment(&store, &repo) {
                return;
            }
            open_main(app, store, config);
        }
        Err(error) => show_welcome(app, config, repo, Some(error.to_string())),
    }
}

fn open_main(app: &adw::Application, store: Arc<ProjectStore>, config: Config) {
    let remote = if config.remote.trim().is_empty() {
        store.sync_status().remote
    } else {
        config.remote.clone()
    };
    let branch = if config.branch.trim().is_empty() {
        store.sync_status().branch
    } else {
        config.branch.clone()
    };
    store.configure_sync(
        if remote.trim().is_empty() {
            None
        } else {
            Some(remote.clone())
        },
        if branch.trim().is_empty() {
            None
        } else {
            Some(branch.clone())
        },
        config.poll_seconds.max(1) as u32,
    );
    store.start_sync();
    let window = Window::open(app, store, config, None);
    dialogs::apply_appearance(&window);
    dialogs::apply_density(&window);
}

/// `OPENBOARD_IMPORT` seeds only an explicitly selected, empty test repository. It is a real
/// import through the core; it never writes a sample into a normal repository.
fn seed_from_environment(store: &ProjectStore, repo: &str) -> bool {
    let Ok(path) = std::env::var("OPENBOARD_IMPORT") else {
        return true;
    };
    if path.trim().is_empty() {
        return true;
    }
    if std::env::var("OPENBOARD_REPO").is_err() {
        eprintln!("openboard: OPENBOARD_IMPORT is ignored without an explicit OPENBOARD_REPO");
        return true;
    }
    if !store.projects(true).unwrap_or_default().is_empty() {
        eprintln!("openboard: OPENBOARD_IMPORT is ignored because {repo} is not empty");
        return true;
    }
    let json = match std::fs::read_to_string(&path) {
        Ok(json) => json,
        Err(error) => {
            eprintln!("openboard: could not read {path}: {error}");
            return false;
        }
    };
    match store.import_json(json, ImportMode::Replace) {
        Ok(_) => true,
        Err(error) => {
            eprintln!("openboard: could not import {path}: {error}");
            false
        }
    }
}

fn show_welcome(app: &adw::Application, config: Config, repo: String, error: Option<String>) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("OpenBoard")
        .default_width(760)
        .default_height(620)
        .build();
    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(140);

    let status = adw::StatusPage::new();
    status.set_icon_name(Some("folder-open-symbolic"));
    status.set_title("Welcome to OpenBoard");
    status.set_description(Some(
        "Projects live in a human-readable git repository. Create one, clone one, or open an existing folder.",
    ));
    if let Some(error) = &error {
        let label = gtk::Label::new(Some(error));
        label.set_wrap(true);
        label.add_css_class("error");
        status.set_child(Some(&label));
    }
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::Center);
    let create = gtk::Button::with_label("Create Repository");
    create.add_css_class("suggested-action");
    create.add_css_class("pill");
    let clone = gtk::Button::with_label("Clone Repository");
    clone.add_css_class("pill");
    let open = gtk::Button::with_label("Open Folder…");
    open.add_css_class("pill");
    buttons.append(&create);
    buttons.append(&clone);
    buttons.append(&open);
    let welcome = gtk::Box::new(gtk::Orientation::Vertical, 12);
    welcome.set_valign(gtk::Align::Center);
    welcome.append(&status);
    welcome.append(&buttons);
    stack.add_named(&welcome, Some("welcome"));

    let create_form = repo_form(
        app,
        &window,
        &stack,
        RepoAction::Create,
        &config,
        repo.clone(),
        error.clone(),
    );
    let clone_form = repo_form(
        app,
        &window,
        &stack,
        RepoAction::Clone,
        &config,
        repo,
        error,
    );
    stack.add_named(&create_form, Some("create"));
    stack.add_named(&clone_form, Some("clone"));

    let header = adw::HeaderBar::new();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    window.set_content(Some(&toolbar));

    let stack_for_create = stack.clone();
    create.connect_clicked(move |_| stack_for_create.set_visible_child_name("create"));
    let stack_for_clone = stack.clone();
    clone.connect_clicked(move |_| stack_for_clone.set_visible_child_name("clone"));
    let app = app.clone();
    let window_for_open = window.clone();
    open.connect_clicked(move |_| {
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Open an OpenBoard repository");
        let app = app.clone();
        let window = window_for_open.clone();
        dialog.select_folder(
            Some(&window_for_open),
            None::<&gio::Cancellable>,
            move |result| {
                let Ok(folder) = result else { return };
                let Some(path) = folder.path() else { return };
                match ProjectStore::open(path.to_string_lossy().into_owned()) {
                    Ok(store) => {
                        let mut config = Config::load();
                        config.repo = Some(path.to_string_lossy().into_owned());
                        let _ = config.save();
                        open_main(&app, store, config);
                        window.close();
                    }
                    Err(error) => {
                        let alert = adw::AlertDialog::new(
                            Some("Not an OpenBoard repository"),
                            Some(&error.to_string()),
                        );
                        alert.add_response("close", "Close");
                        alert.present(Some(&window));
                    }
                }
            },
        );
    });
    window.present();
}

#[derive(Clone, Copy)]
enum RepoAction {
    Create,
    Clone,
}

fn repo_form(
    app: &adw::Application,
    window: &adw::ApplicationWindow,
    stack: &gtk::Stack,
    action: RepoAction,
    config: &Config,
    repo: String,
    error: Option<String>,
) -> gtk::Widget {
    let form = gtk::Box::new(gtk::Orientation::Vertical, 10);
    form.set_margin_top(28);
    form.set_margin_bottom(28);
    form.set_margin_start(28);
    form.set_margin_end(28);
    form.set_valign(gtk::Align::Center);
    form.set_halign(gtk::Align::Fill);
    let title = gtk::Label::new(Some(match action {
        RepoAction::Create => "Create a repository",
        RepoAction::Clone => "Clone a repository",
    }));
    title.add_css_class("title-1");
    title.set_xalign(0.0);
    form.append(&title);

    let location = gtk::Entry::new();
    location.set_text(&repo);
    form.append(&field("Folder", &location));
    let url = gtk::Entry::new();
    url.set_placeholder_text(Some("https://… or git@…"));
    if matches!(action, RepoAction::Clone) {
        form.append(&field("URL", &url));
    }
    let remote = gtk::Entry::new();
    if matches!(action, RepoAction::Create) {
        form.append(&field("Remote (optional)", &remote));
    }
    let branch = gtk::Entry::new();
    branch.set_placeholder_text(Some("main"));
    form.append(&field("Branch (optional)", &branch));

    let error_label = gtk::Label::new(error.as_deref());
    error_label.set_wrap(true);
    error_label.add_css_class("error");
    error_label.set_visible(error.is_some());
    form.append(&error_label);

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let back = gtk::Button::with_label("Back");
    let submit = gtk::Button::with_label(match action {
        RepoAction::Create => "Create",
        RepoAction::Clone => "Clone",
    });
    submit.add_css_class("suggested-action");
    back.add_css_class("pill");
    submit.add_css_class("pill");
    buttons.append(&back);
    buttons.append(&submit);
    form.append(&buttons);

    let stack_for_back = stack.clone();
    back.connect_clicked(move |_| stack_for_back.set_visible_child_name("welcome"));

    let app = app.clone();
    let window = window.clone();
    let branch_value = branch.clone();
    let location_value = location.clone();
    let remote_value = remote.clone();
    let url_value = url.clone();
    let config = config.clone();
    submit.connect_clicked(move |_| {
        let result = match action {
            RepoAction::Create => {
                let remote_text = remote_value.text().trim().to_string();
                let branch_text = branch_value.text().trim().to_string();
                ProjectStore::create(
                    location_value.text().trim().to_string(),
                    if remote_text.is_empty() {
                        None
                    } else {
                        Some(remote_text.clone())
                    },
                    if branch_text.is_empty() {
                        None
                    } else {
                        Some(branch_text.clone())
                    },
                )
            }
            RepoAction::Clone => {
                let branch_text = branch_value.text().trim().to_string();
                ProjectStore::clone(
                    location_value.text().trim().to_string(),
                    url_value.text().trim().to_string(),
                    if branch_text.is_empty() {
                        None
                    } else {
                        Some(branch_text)
                    },
                )
            }
        };
        match result {
            Ok(store) => {
                let mut config: Config = config.clone();
                config.repo = Some(location_value.text().trim().to_string());
                match action {
                    RepoAction::Create => config.remote = remote_value.text().trim().to_string(),
                    RepoAction::Clone => config.remote = url_value.text().trim().to_string(),
                }
                config.branch = branch_value.text().trim().to_string();
                let _ = config.save();
                open_main(&app, store, config);
                window.close();
            }
            Err(value) => {
                error_label.set_text(&value.to_string());
                error_label.set_visible(true);
            }
        }
    });
    form.upcast()
}

fn field(label: &str, widget: &impl IsA<gtk::Widget>) -> gtk::Widget {
    let container = gtk::Box::new(gtk::Orientation::Vertical, 3);
    let label = gtk::Label::new(Some(label));
    label.set_xalign(0.0);
    label.add_css_class("caption");
    label.add_css_class("dim-label");
    container.append(&label);
    container.append(widget);
    container.upcast()
}

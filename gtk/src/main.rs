//! OpenBoard for Linux: a native GTK4 and libadwaita app on the portable git-backed core.

mod app;
mod board;
mod config;
mod dialogs;
mod markdown;
mod task_panel;
mod window;

fn main() -> gtk::glib::ExitCode {
    app::run()
}

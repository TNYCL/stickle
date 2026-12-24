mod app;
mod debounce;
mod editor;
mod note_text;
mod note_window;
mod overview;
mod shell;
mod style;
mod toolbar;

fn main() -> gtk::glib::ExitCode {
    if std::env::args().any(|arg| arg == "--version") {
        println!("stickle {}", env!("CARGO_PKG_VERSION"));
        return gtk::glib::ExitCode::SUCCESS;
    }
    app::run()
}

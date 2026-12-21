mod editor;
mod theme;

use gpui::{
    App, AppContext, Bounds, Context, Entity, Focusable, KeyBinding, Window, WindowBounds, WindowOptions, actions,
    div, prelude::*, px, size,
};

use editor::{Editor, primary};

actions!(app, [Quit]);

struct Workspace {
    editor: Entity<Editor>,
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(theme::color(theme::BACKGROUND))
            .child(self.editor.clone())
    }
}

fn main() {
    let path = std::env::args().nth(1);
    let text = path
        .as_deref()
        .map(|path| std::fs::read_to_string(path).unwrap_or_default())
        .unwrap_or_default();
    gpui_platform::application().run(move |cx: &mut App| {
        editor::bind_keys(cx);
        cx.bind_keys([KeyBinding::new(primary!("q"), Quit, None)]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        let bounds = Bounds::centered(None, size(px(960.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                let editor = cx.new(|cx| Editor::new(&text, cx));
                window.focus(&editor.focus_handle(cx), cx);
                cx.new(|_| Workspace { editor })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

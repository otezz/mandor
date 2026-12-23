//! Pictures in a conversation, and seeing one large, without a window.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use mandor_ui::app::App;
use mandor_ui::chat::ChatModel;
use mandor_ui::conversation::Conversation;
use mandor_ui::{demo, views};
use rune::{Env, ImageCache, Key, Runtime};
use serde_json::json;

fn picture(w: u32, h: u32) -> String {
    let mut bytes = std::io::Cursor::new(Vec::new());
    let made = image::DynamicImage::new_rgb8(w, h);
    made.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
}

/// A conversation with a picture sent, and one shown in a reply.
fn app() -> App {
    let small = format!("data:image/png;base64,{}", picture(24, 18));
    let mut model = ChatModel::new("/tmp", 0);
    model.apply_events(&[
        json!({"type": "mandor_user", "text": "look", "images": [small]}),
        json!({"type": "assistant", "message": {"content": [
            {"type": "text", "text": "Here:\n\n![A chart](/tmp/chart.png)"},
        ]}}),
    ]);
    let mut app = demo::app();
    app.pictures = Some(Rc::new(ImageCache::new(Arc::new(|| {}))));
    app.put_conversation(demo::here("stream"), Conversation::ready(model));
    app
}

fn window(app: App) -> Runtime<App> {
    let mut rt = Runtime::new(app, views::root, (1240.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<App>) {
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(5));
        rt.invalidate();
        rt.frame(0.05);
    }
}

#[test]
fn a_sent_picture_is_seen_large_and_closed_again() {
    let mut rt = window(app());
    let sent = rt.elements().into_iter().filter_map(|e| e.key);
    let sent = sent.into_iter().find(|k| k.starts_with("sent-"));
    rt.click(&sent.expect("a small picture"));
    settle(&mut rt);
    assert!(rt.find("viewer").is_some());
    rt.key(Key::Escape.into());
    settle(&mut rt);
    assert!(rt.find("viewer").is_none());
    assert!(rt.state.viewing.is_none());
}

#[test]
fn a_picture_in_a_reply_shows_once_it_is_there() {
    let mut rt = window(app());
    let shown = |rt: &Runtime<App>| {
        let mut all = rt.elements().into_iter();
        all.any(|e| e.label.as_deref() == Some("A chart") && e.role == "button")
    };
    assert!(!shown(&rt), "only its name so far");
    let cache = rt.state.pictures.clone();
    let c = rt.state.conversation_mut().unwrap();
    let chart = "/tmp/chart.png".to_owned();
    assert_eq!(c.new_pictures(), [(chart.clone(), chart)]);
    c.image(cache.as_deref(), "/tmp/chart.png", &picture(300, 200));
    settle(&mut rt);
    let labels: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|e| e.label.as_deref() == Some("A chart"))
        .map(|e| (e.role.to_string(), e.rect))
        .collect();
    let [x, y, w, h] = labels.first().expect("the chart").1;
    assert!(w > 200.0, "{labels:?}");
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    settle(&mut rt);
    assert_eq!(rt.state.viewing.as_deref(), Some("/tmp/chart.png"));
    assert!(rt.find("viewer").is_some());
}

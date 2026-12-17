// Arrastar e soltar para reordenar linhas de uma ListBox (editores de marcadores e favoritos).
use gtk::{gdk, glib, prelude::*};
use std::rc::Rc;

// Move o item `from` para antes/depois de `dst`.
pub fn move_item<T>(v: &mut Vec<T>, from: usize, dst: usize, after: bool) {
    if from >= v.len() || dst >= v.len() || from == dst { return; }
    let item = v.remove(from);
    let dst = if from < dst { dst - 1 } else { dst };
    v.insert(if after { dst + 1 } else { dst }, item);
}

fn mark(row: &gtk::ListBoxRow, after: Option<bool>) {
    row.remove_css_class("gv-drop-before");
    row.remove_css_class("gv-drop-after");
    match after { Some(true) => row.add_css_class("gv-drop-after"), Some(false) => row.add_css_class("gv-drop-before"), None => {} }
}

// `index`: posição desta linha na lista de dados; `on_move(de, para, depois)` faz a troca nos dados e remonta.
pub fn attach(row: &gtk::ListBoxRow, section: &'static str, index: usize, on_move: Rc<dyn Fn(usize, usize, bool)>) {
    let payload = format!("{section}\n{index}");
    let src = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
    src.connect_prepare(move |_, _, _| Some(gdk::ContentProvider::for_value(&payload.to_value())));
    { let r = row.downgrade(); src.connect_drag_begin(move |s, _| { if let Some(r) = r.upgrade() { s.set_icon(Some(&gtk::WidgetPaintable::new(Some(&r))), 0, 0); } }); }
    row.add_controller(src);

    let dt = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
    dt.set_preload(true);
    let same = move |v: Option<&glib::Value>| v.and_then(|v| v.get::<String>().ok()).map_or(false, |s| s.split_once('\n').map_or(false, |(sec, _)| sec == section));
    {
        let r = row.downgrade();
        dt.connect_motion(move |t, _, y| {
            let Some(r) = r.upgrade() else { return gdk::DragAction::empty() };
            if !same(t.value().as_ref()) { mark(&r, None); return gdk::DragAction::empty(); }
            mark(&r, Some(y > r.height() as f64 / 2.0));
            gdk::DragAction::MOVE
        });
    }
    { let r = row.downgrade(); dt.connect_leave(move |_| { if let Some(r) = r.upgrade() { mark(&r, None); } }); }
    {
        let r = row.downgrade();
        dt.connect_drop(move |_, v, _, y| {
            let Some(r) = r.upgrade() else { return false };
            mark(&r, None);
            let Some(from) = v.get::<String>().ok().and_then(|s| s.split_once('\n').and_then(|(sec, i)| (sec == section).then(|| i.parse::<usize>().ok()).flatten())) else { return false };
            let after = y > r.height() as f64 / 2.0;
            let on_move = on_move.clone();
            glib::idle_add_local_once(move || on_move(from, index, after));
            true
        });
    }
    row.add_controller(dt);
}

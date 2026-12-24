// Arrastar e soltar arquivos: arrastar itens da view (para pastas, para o fundo da view, para a lateral ou para
// outros programas) e soltar arquivos vindos de fora. Quem executa é a ação `win.drop-files` (copiar/mover),
// `win.drop-link` (atalho) ou `win.drop-urls` (baixar URI remota, ex. imagem arrastada do navegador — ela vem
// como text/uri-list http(s), sem caminho local, e antes era descartada em silêncio). Quando o navegador não
// oferece uri-list, um segundo alvo assíncrono aceita text/html, text/x-moz-url e os bytes da imagem.
// O protocolo Wayland não tem ação LINK (o GDK converte em COPY), então Ctrl+Shift
// é lido dos modificadores do teclado, não de `GdkDragAction`.
use crate::icon::FileIcon;
use gtk::{gdk, gio, glib, prelude::*};
use std::{cell::Cell, os::unix::fs::MetadataExt, path::{Path, PathBuf}, rc::Rc};

thread_local! { static MODS: Cell<gdk::ModifierType> = const { Cell::new(gdk::ModifierType::empty()) }; }

fn note_mods(m: gdk::ModifierType) { MODS.with(|c| c.set(m)); }
fn mods() -> gdk::ModifierType { MODS.with(|c| c.get()) }

fn mod_bit(key: gdk::Key) -> Option<gdk::ModifierType> {
    if key == gdk::Key::Control_L || key == gdk::Key::Control_R { Some(gdk::ModifierType::CONTROL_MASK) }
    else if key == gdk::Key::Shift_L || key == gdk::Key::Shift_R { Some(gdk::ModifierType::SHIFT_MASK) }
    else { None }
}

// A janela acompanha Ctrl/Shift mesmo quando o ponteiro está parado (o arrasto nem sempre gera motion).
pub fn track_modifiers(w: &impl IsA<gtk::Widget>) {
    let k = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    k.connect_key_pressed(|_, key, _, state| {
        let mut m = state;
        if let Some(b) = mod_bit(key) { m.insert(b); }
        note_mods(m);
        glib::Propagation::Proceed
    });
    k.connect_key_released(|_, key, _, state| {
        let mut m = state;
        if let Some(b) = mod_bit(key) { m.remove(b); }
        note_mods(m);
    });
    w.as_ref().add_controller(k);
}

// Durante motion/enter o evento ainda está aí; no drop (assíncrono) usa o último estado guardado.
fn observe(t: &gtk::DropTarget) {
    if t.current_event().is_some() { note_mods(t.current_event_state()); }
}

#[derive(Clone, Copy, PartialEq)]
enum Op { Copy, Move, Link }

fn decide(mods: gdk::ModifierType, actions: gdk::DragAction, srcs: &[PathBuf], dest: &Path) -> Op {
    let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
    let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
    if ctrl && shift { return Op::Link; }
    if ctrl { return Op::Copy; }
    if shift { return Op::Move; }
    if link_only(actions) { return Op::Link; }
    if wants_move(actions, srcs, dest) { Op::Move } else { Op::Copy }
}

// Ação que o GTK aceita. No Wayland LINK não está entre as oferecidas: devolvemos COPY para o soltar
// não ser recusado, e o `decide` (pelos modificadores) é quem cria o atalho.
fn preferred(t: &gtk::DropTarget) -> gdk::DragAction {
    observe(t);
    let mods = mods();
    let offered = t.current_drop().map(|d| d.actions()).unwrap_or(gdk::DragAction::COPY | gdk::DragAction::MOVE | gdk::DragAction::LINK);
    let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
    let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
    let want = if ctrl && shift { gdk::DragAction::LINK }
        else if ctrl { gdk::DragAction::COPY }
        else if shift { gdk::DragAction::MOVE }
        else if offered.contains(gdk::DragAction::MOVE) { gdk::DragAction::MOVE }
        else { gdk::DragAction::COPY };
    if offered.contains(want) { want }
    else if offered.contains(gdk::DragAction::COPY) { gdk::DragAction::COPY }
    else if offered.contains(gdk::DragAction::MOVE) { gdk::DragAction::MOVE }
    else { want }
}

fn selected_files(sel: &gtk::MultiSelection) -> Vec<gio::File> {
    let bits = sel.selection();
    (0..bits.size() as u32)
        .filter_map(|n| sel.item(bits.nth(n)).and_downcast::<gio::FileInfo>())
        .filter_map(|i| i.attribute_object("standard::file").and_downcast::<gio::File>())
        .collect()
}

fn view_of(w: &gtk::Widget) -> Option<gtk::Widget> {
    let mut p = Some(w.clone());
    while let Some(x) = p {
        if x.is::<gtk::GridView>() || x.is::<gtk::ColumnView>() { return Some(x); }
        p = x.parent();
    }
    None
}

// Miniaturas distintas dos itens selecionados que estão na tela (o arrastado por cima). No máximo 3.
fn drag_snaps(origin: &gtk::Widget, sel: &gtk::MultiSelection) -> Vec<gtk::Widget> {
    let dragged = crate::icon::find_icon(origin).map(|i| i.pos());
    let Some(view) = view_of(origin) else { return vec![origin.clone()] };
    let mut top: Option<gtk::Widget> = None;
    let mut others = Vec::new();
    let mut ch = view.first_child();
    while let Some(row) = ch {
        ch = row.next_sibling();
        let Some(icon) = crate::icon::find_icon(&row) else { continue };
        let pos = icon.pos();
        if !sel.is_selected(pos) { continue; }
        let cell = icon.parent().unwrap_or_else(|| icon.upcast());
        if Some(pos) == dragged { top = Some(cell); } else { others.push(cell); }
    }
    let mut out = Vec::new();
    if let Some(t) = top { out.push(t); }
    out.extend(others.into_iter().take(2));
    if out.is_empty() { out.push(origin.clone()); }
    out
}

fn collect_icons(w: &gtk::Widget, out: &mut Vec<FileIcon>) {
    if let Ok(i) = w.clone().downcast::<FileIcon>() { out.push(i); return; }
    let mut c = w.first_child();
    while let Some(ch) = c {
        collect_icons(&ch, out);
        c = ch.next_sibling();
    }
}

// Torna a célula uma origem de arrasto: arrasta toda a seleção (e seleciona o item se ele não estava selecionado).

// No X11, a janela do ícone de arrasto precisa ser _NET_WM_WINDOW_TYPE_DND: é assim que o
// compositor (Muffin) a reconhece e a esconde da seleção sob o cursor. Sem o tipo, o
// Cinnamon pega o ícone em vez do painel e nunca traz o app ao foco ao arrastar sobre ele.
// O GTK4 não marca o tipo na superfície do arrasto, então marcamos direto no X11.
#[cfg(target_os = "linux")]
fn mark_dnd_window(surface: &gdk::Surface) {
    use std::ffi::{c_char, c_int, c_ulong, c_void, CString};
    if surface.display().backend() != gdk::Backend::X11 { return; }
    #[link(name = "X11")]
    extern "C" {
        fn gdk_x11_display_get_xdisplay(display: *mut c_void) -> *mut c_void;
        fn gdk_x11_surface_get_xid(surface: *mut c_void) -> c_ulong;
        fn XInternAtom(display: *mut c_void, name: *const c_char, only_if_exists: c_int) -> c_ulong;
        fn XChangeProperty(display: *mut c_void, window: c_ulong, property: c_ulong, ty: c_ulong,
                           format: c_int, mode: c_int, data: *const u8, nelements: c_int) -> c_int;
        fn XFlush(display: *mut c_void) -> c_int;
    }
    unsafe {
        let display = gdk_x11_display_get_xdisplay(surface.display().as_ptr() as *mut c_void);
        let xid = gdk_x11_surface_get_xid(surface.as_ptr() as *mut c_void);
        if display.is_null() || xid == 0 { return; }
        let atom = |n: &str| XInternAtom(display, CString::new(n).unwrap().as_ptr(), 0);
        let (prop, ty, dnd) = (atom("_NET_WM_WINDOW_TYPE"), atom("ATOM"), atom("_NET_WM_WINDOW_TYPE_DND"));
        XChangeProperty(display, xid, prop, ty, 32, 0, &dnd as *const c_ulong as *const u8, 1);
        XFlush(display);
    }
}
#[cfg(not(target_os = "linux"))]
fn mark_dnd_window(_surface: &gdk::Surface) {}



// Ícone do arrasto como paintable composto (equivalente ao gtk_drag_set_icon_surface do
// Nemo), não widget DragIcon: com widget a janela do ícone nasce sem
// _NET_WM_WINDOW_TYPE_DND, o Muffin não a esconde da seleção sob o cursor e o painel do
// Cinnamon nunca é avisado para trazer o app ao foco. Marcar o tipo depois não adianta.
fn drag_icon_paintable(parts: Vec<(gdk::Paintable, f32, f32, f64, f64)>, w: i32, h: i32, badge: Option<(usize, f64, f64)>) -> Option<gdk::Paintable> {
    let snapshot = gtk::Snapshot::new();
    for (pa, x, y, pw, ph) in &parts {
        snapshot.save();
        snapshot.translate(&gtk::graphene::Point::new(*x, *y));
        pa.snapshot(&snapshot, *pw, *ph);
        snapshot.restore();
    }
    if let Some((n, bx, by)) = badge {
        let cr = snapshot.append_cairo(&gtk::graphene::Rect::new(bx as f32, by as f32, 28.0, 20.0));
        cr.set_source_rgba(0.21, 0.52, 0.89, 1.0);
        cr.arc(bx + 14.0, by + 10.0, 10.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.set_font_size(12.0);
        let text = n.to_string();
        if let Ok(ext) = cr.text_extents(&text) {
            cr.move_to(bx + 14.0 - ext.width() / 2.0, by + 10.0 + ext.height() / 2.0);
            let _ = cr.show_text(&text);
        }
    }
    snapshot.to_paintable(Some(&gtk::graphene::Size::new(w as f32, h as f32)))
}

pub fn install_source(cell: &gtk::Box, icon: &FileIcon, sel: &gtk::MultiSelection) {
    let src = gtk::DragSource::builder().actions(gdk::DragAction::COPY | gdk::DragAction::MOVE | gdk::DragAction::LINK).build();
    {
        let (icon, sel) = (icon.downgrade(), sel.clone());
        src.connect_prepare(move |s, _, _| {
            note_mods(s.current_event_state());
            let icon = icon.upgrade()?;
            // posição atual pela identidade: a guardada no ícone pode estar velha após filtrar, e
            // selecionar a posição velha desselecionava o item arrastado (ou selecionava outro)
            let pos = icon.info().and_then(|i| crate::icon::position_of(&sel, &i)).unwrap_or_else(|| icon.pos());
            if pos != gtk::INVALID_LIST_POSITION && !sel.is_selected(pos) { sel.select_item(pos, true); }
            let files = selected_files(&sel);
            if files.is_empty() { return None; }
            let list = gdk::FileList::from_array(&files);
            // text/uri-list explícito junto do FileList: é o tipo que o painel do Cinnamon
            // (e alvos XDND em geral) reconhece para trazer o aplicativo/pasta ao foco ao
            // passar o arrasto sobre ele; só o FileList não disparava isso.
            let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
            let uris = crate::window::uri_list(&paths);
            Some(gdk::ContentProvider::new_union(&[
                gdk::ContentProvider::for_value(&list.to_value()),
                gdk::ContentProvider::for_bytes("text/uri-list", &glib::Bytes::from(uris.as_bytes())),
            ]))
        });
    }
    {
        let (c, sel) = (cell.downgrade(), sel.clone());
        src.connect_drag_begin(move |s, drag| {
            note_mods(s.current_event_state());
            // A janela do ícone de arrasto não pode entrar na seleção do compositor: o
            // Cinnamon pega o ator sob o cursor para avisar o painel (trazer o app ao foco
            // ao passar sobre ele), e se pegar o ícone do arrasto, o painel nunca é avisado.
            if let Some(surface) = drag.drag_surface() {
                mark_dnd_window(&surface);
                surface.set_input_region(&gtk::cairo::Region::create());
                // o GTK pode redefinir a região ao mapear o ícone: reaplica depois
                glib::idle_add_local_once(move || {
                    surface.set_input_region(&gtk::cairo::Region::create());
                });
            }
            let Some(c) = c.upgrade() else { return };
            let n = sel.selection().size() as usize;
            // na lista a célula é a coluna Nome inteira (larga): a imagem do arrasto vira uma faixa
            // enorme e o selo com a contagem cai longe do cursor. Lá, só os ícones/miniaturas.
            if crate::icon::find_icon(c.upcast_ref()).map_or(false, |i| i.is_list()) {
                let mut parts = Vec::new();
                if let Some(view) = view_of(c.upcast_ref()) {
                    let mut icons = Vec::new();
                    collect_icons(&view, &mut icons);
                    let dragged = crate::icon::find_icon(c.upcast_ref()).map(|i| i.pos());
                    icons.sort_by_key(|i| if Some(i.pos()) == dragged { 0 } else { 1 });
                    for icon in icons {
                        if parts.len() >= 3 { break; }
                        if !sel.is_selected(icon.pos()) { continue; }
                        let Some(pa) = icon.drag_paintable() else { continue };
                        let off = (parts.len() * 10) as f32;
                        parts.push((pa, off, off, 56.0, 56.0));
                    }
                }
                if let Some(pa) = drag_icon_paintable(parts, 76, 76, (n > 1).then_some((n, 44.0, 0.0))) {
                    s.set_icon(Some(&pa), 28, 28);
                }
                return;
            }
            let snaps = drag_snaps(c.upcast_ref(), &sel);
            let (w, h) = (c.width().max(1), c.height().max(1));
            let mut parts = Vec::new();
            for i in (0..snaps.len()).rev() {
                let cell = &snaps[i];
                let (cw, ch) = (cell.width().max(1), cell.height().max(1));
                let pa: gdk::Paintable = gtk::WidgetPaintable::new(Some(cell)).upcast();
                parts.push((pa, (i * 10) as f32, (i * 10) as f32, cw as f64, ch as f64));
            }
            if let Some(pa) = drag_icon_paintable(parts, w + 20, h + 20, (n > 1).then_some((n, (w - 24) as f64, 0.0))) {
                s.set_icon(Some(&pa), w / 2, h / 3);
            }
        });
    }
    cell.add_controller(src);
}

// Decide entre copiar e mover: Ctrl força cópia e Shift força mover.
// Sem modificador, move dentro do mesmo disco e copia entre discos.
// Ctrl+Shift: link. No X11 o GDK deixa só a ação LINK; no Wayland ela nem aparece (vira COPY).
fn link_only(actions: gdk::DragAction) -> bool {
    actions.contains(gdk::DragAction::LINK) && !actions.contains(gdk::DragAction::COPY) && !actions.contains(gdk::DragAction::MOVE)
}

fn wants_move(actions: gdk::DragAction, srcs: &[PathBuf], dest: &Path) -> bool {
    let can_move = actions.contains(gdk::DragAction::MOVE);
    let can_copy = actions.contains(gdk::DragAction::COPY);
    if !can_move { return false; }
    if !can_copy { return true; }
    let dd = std::fs::metadata(dest).map(|m| m.dev()).ok();
    srcs.iter().all(|s| std::fs::metadata(s).map(|m| Some(m.dev()) == dd).unwrap_or(false))
}

// Torna `widget` um destino de arquivos soltos. `dest` devolve a pasta de destino no momento do soltar
// (None = não aceita). Com `hover`, o widget ganha a classe `gv-drop-hover` enquanto algo passa por cima.
pub fn install_target(widget: &impl IsA<gtk::Widget>, dest: Rc<dyn Fn() -> Option<PathBuf>>, hover: bool) {
    let w = widget.as_ref().clone();
    let dt = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE | gdk::DragAction::LINK);
    dt.set_preload(false);
    {
        let (w, d) = (w.downgrade(), dest.clone());
        dt.connect_enter(move |t, _, _| {
            let Some(w) = w.upgrade() else { return gdk::DragAction::empty() };
            if d().is_none() { return gdk::DragAction::empty(); }
            if hover { w.add_css_class("gv-drop-hover"); }
            preferred(t)
        });
    }
    {
        let (w, d) = (w.downgrade(), dest.clone());
        dt.connect_motion(move |t, _, _| {
            let Some(w) = w.upgrade() else { return gdk::DragAction::empty() };
            if d().is_none() { return gdk::DragAction::empty(); }
            if hover { w.add_css_class("gv-drop-hover"); }
            preferred(t)
        });
    }
    { let w = w.downgrade(); dt.connect_leave(move |_| { if let Some(w) = w.upgrade() { w.remove_css_class("gv-drop-hover"); } }); }
    {
        let (w, dest) = (w.downgrade(), dest.clone());
        dt.connect_drop(move |t, v, _, _| {
            let Some(w) = w.upgrade() else { return false };
            w.remove_css_class("gv-drop-hover");
            observe(t);
            let Some(dest) = dest() else { return false };
            let Ok(list) = v.get::<gdk::FileList>() else { return false };
            // local copia/move/link; remoto (http do navegador, smb sem montar…) baixa para a pasta
            let (mut srcs, mut uris): (Vec<PathBuf>, Vec<String>) = (Vec::new(), Vec::new());
            for f in list.files() {
                match f.path() {
                    Some(path) => srcs.push(path),
                    None => {
                        let uri = f.uri().to_string();
                        let scheme = uri.split(':').next().unwrap_or("");
                        if !matches!(scheme, "file" | "trash" | "computer") { uris.push(uri); }
                    }
                }
            }
            if srcs.is_empty() && uris.is_empty() { return false; }
            let actions = t.current_drop().map_or(gdk::DragAction::MOVE, |d| d.actions());
            let dest_s = dest.to_string_lossy().into_owned();
            if !uris.is_empty() {
                let args = (dest_s.clone(), uris).to_variant();
                let w2 = w.clone();
                glib::idle_add_local_once(move || { let _ = w2.activate_action("win.drop-urls", Some(&args)); });
            }
            if !srcs.is_empty() {
                let args_paths = srcs.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>();
                let w2 = w.clone();
                match decide(mods(), actions, &srcs, &dest) {
                    Op::Link => {
                        let args = (dest_s, args_paths).to_variant();
                        glib::idle_add_local_once(move || { let _ = w2.activate_action("win.drop-link", Some(&args)); });
                    }
                    op => {
                        let args = (op == Op::Move, dest_s, args_paths).to_variant();
                        glib::idle_add_local_once(move || { let _ = w2.activate_action("win.drop-files", Some(&args)); });
                    }
                }
            }
            true
        });
    }
    w.add_controller(dt);
    install_browser_target(&w, dest, hover);
}
// ---------- arrastar do navegador sem text/uri-list ----------
// Nem todo navegador oferece uri-list ao arrastar uma imagem: o Firefox oferece text/html,
// text/x-moz-url e XdndDirectSave0 (este último o GTK4 não expõe), e alguns oferecem os bytes da
// imagem (image/png…). Este alvo assíncrono cobre esses casos. Ele só aceita o arrasto quando NÃO há
// uri-list/FileList — senão o alvo síncrono acima já cuida, e aceitar nos dois duplicaria o download.
const BROWSER_MIMES: &[&str] = &[
    "text/html", "text/x-moz-url", "_NETSCAPE_URL",
    "image/png", "image/jpeg", "image/gif", "image/webp", "image/svg+xml",
    "image/bmp", "image/tiff", "image/avif",
];

fn install_browser_target(w: &gtk::Widget, dest: Rc<dyn Fn() -> Option<PathBuf>>, hover: bool) {
    let formats = gdk::ContentFormats::new(BROWSER_MIMES);
    let dt = gtk::DropTargetAsync::new(Some(formats), gdk::DragAction::COPY);
    {
        let d = dest.clone();
        dt.connect_accept(move |_, drop| {
            let f = drop.formats();
            d().is_some()
                && !f.contain_mime_type("text/uri-list")
                && !f.contains_type(gdk::FileList::static_type())
                && BROWSER_MIMES.iter().any(|m| f.contain_mime_type(m))
        });
    }
    {
        let (w, d) = (w.downgrade(), dest.clone());
        dt.connect_drag_enter(move |_, _, _, _| {
            let Some(w) = w.upgrade() else { return gdk::DragAction::empty() };
            if d().is_none() { return gdk::DragAction::empty(); }
            if hover { w.add_css_class("gv-drop-hover"); }
            gdk::DragAction::COPY
        });
    }
    {
        let (w, d) = (w.downgrade(), dest.clone());
        dt.connect_drag_motion(move |_, _, _, _| {
            let Some(w) = w.upgrade() else { return gdk::DragAction::empty() };
            if d().is_none() { return gdk::DragAction::empty(); }
            if hover { w.add_css_class("gv-drop-hover"); }
            gdk::DragAction::COPY
        });
    }
    { let w = w.downgrade(); dt.connect_drag_leave(move |_, _| { if let Some(w) = w.upgrade() { w.remove_css_class("gv-drop-hover"); } }); }
    {
        let w = w.downgrade();
        dt.connect_drop(move |_, drop, _, _| {
            let Some(w) = w.upgrade() else { return false };
            w.remove_css_class("gv-drop-hover");
            let Some(dest) = dest() else { return false };
            let offered = drop.formats();
            let queue: Vec<&'static str> = BROWSER_MIMES.iter().copied()
                .filter(|m| offered.contain_mime_type(m)).collect();
            if queue.is_empty() { return false; }
            read_browser_drop(drop.clone(), queue, w, dest);
            true
        });
    }
    w.add_controller(dt);
}

// Lê o primeiro formato que render uma URI baixável; se o HTML não tiver imagem/link aproveitável,
// tenta o próximo (ex.: os bytes da imagem). Só então fecha o arrasto com COPY (ou rejeita).
fn read_browser_drop(drop: gdk::Drop, mut queue: Vec<&'static str>, w: gtk::Widget, dest: PathBuf) {
    if queue.is_empty() {
        drop.finish(gdk::DragAction::empty());
        return;
    }
    let mime = queue.remove(0);
    let drop2 = drop.clone();
    drop.read_async(&[mime], glib::Priority::DEFAULT, None::<&gio::Cancellable>, move |res| {
        let Ok((stream, _)) = res else {
            read_browser_drop(drop2, queue, w, dest);
            return;
        };
        glib::MainContext::default().spawn_local(async move {
            let mut data: Vec<u8> = Vec::new();
            loop {
                match stream.read_bytes_future(64 * 1024, glib::Priority::DEFAULT).await {
                    Ok(bytes) if !bytes.is_empty() => data.extend_from_slice(&bytes),
                    Ok(_) => break,
                    Err(_) => { data.clear(); break; }
                }
                if data.len() > 256 * 1024 * 1024 { data.clear(); break; } // arrasto não é download de 256 MiB
            }
            match browser_uri(mime, &data) {
                Some(uri) => {
                    let args = (dest.to_string_lossy().into_owned(), vec![uri]).to_variant();
                    let _ = w.activate_action("win.drop-urls", Some(&args));
                    drop2.finish(gdk::DragAction::COPY);
                }
                None => read_browser_drop(drop2, queue, w, dest),
            }
        });
    });
}

// URI baixável a partir do conteúdo arrastado: imagem/link do HTML, primeira linha do moz-url, ou os
// bytes da imagem como data: URI (o motor de download grava igual).
fn browser_uri(mime: &str, data: &[u8]) -> Option<String> {
    if mime.starts_with("image/") {
        if data.is_empty() { return None; }
        return Some(format!("data:{mime};base64,{}", base64_encode(data)));
    }
    let text = decode_moz_text(data);
    let uri = match mime {
        "text/html" => html_image_or_link(&text)?,
        _ => text.lines().next()?.trim().to_string(),
    };
    let scheme = uri.split(':').next().unwrap_or("");
    matches!(scheme, "http" | "https" | "ftp" | "ftps" | "data").then_some(uri)
}

// text/x-moz-url vem em UTF-16LE ("URL\nTítulo"); _NETSCAPE_URL e HTML vêm em UTF-8.
fn decode_moz_text(data: &[u8]) -> String {
    let utf16 = data.len() >= 2 && data.iter().skip(1).step_by(2).take(16).filter(|b| **b == 0).count() >= 4;
    if utf16 {
        let units: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(data).into_owned()
    }
}

fn html_unescape(s: &str) -> String {
    let mut out = s.replace("&amp;", "&").replace("&quot;", "\"")
        .replace("&#39;", "'").replace("&apos;", "'")
        .replace("&lt;", "<").replace("&gt;", ">");
    // entidades numéricas &#123; / &#x7b;
    while let Some(start) = out.find("&#") {
        let Some(end) = out[start..].find(';') else { break };
        let body = &out[start + 2..start + end];
        let code = body.strip_prefix(['x', 'X'])
            .and_then(|h| u32::from_str_radix(h, 16).ok())
            .or_else(|| body.parse::<u32>().ok());
        let Some(ch) = code.and_then(char::from_u32) else { break };
        out.replace_range(start..start + end + 1, &ch.to_string());
    }
    out
}

// Valor de um atributo (src/href/srcset) dentro de uma tag, com aspas simples, duplas ou sem aspas.
fn html_attr(tag: &str, attr: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(pos) = lower[from..].find(attr) {
        let at = from + pos;
        let before_ok = at == 0 || !lower.as_bytes()[at - 1].is_ascii_alphanumeric() && lower.as_bytes()[at - 1] != b'-';
        let rest = tag[at + attr.len()..].trim_start();
        if before_ok {
            if let Some(rest) = rest.strip_prefix('=') {
                let rest = rest.trim_start();
                let value = if let Some(r) = rest.strip_prefix('"') {
                    r.split('"').next().unwrap_or("")
                } else if let Some(r) = rest.strip_prefix('\'') {
                    r.split('\'').next().unwrap_or("")
                } else {
                    rest.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or("")
                };
                if !value.is_empty() { return Some(html_unescape(value)); }
            }
        }
        from = at + attr.len();
    }
    None
}

// Primeira imagem do HTML (src, ou o primeiro candidato do srcset), senão o primeiro link.
fn html_image_or_link(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(pos) = lower[from..].find("<img") {
        let start = from + pos;
        let end = lower[start..].find('>').map(|e| start + e).unwrap_or(html.len());
        let tag = &html[start..end];
        if let Some(src) = html_attr(tag, "src") {
            if src.starts_with("http") || src.starts_with("data:") { return Some(src); }
        }
        if let Some(srcset) = html_attr(tag, "srcset") {
            if let Some(first) = srcset.split(',').next() {
                let url = first.trim().split_whitespace().next().unwrap_or("");
                if url.starts_with("http") { return Some(url.to_string()); }
            }
        }
        from = end;
    }
    let mut from = 0;
    while let Some(pos) = lower[from..].find("<a") {
        let start = from + pos;
        let end = lower[start..].find('>').map(|e| start + e).unwrap_or(html.len());
        if let Some(href) = html_attr(&html[start..end], "href") {
            if href.starts_with("http") || href.starts_with("ftp") { return Some(href); }
        }
        from = end;
    }
    None
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        out.push(TABLE[(b[0] >> 2) as usize] as char);
        out.push(TABLE[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(b[2] & 63) as usize] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_image_link_and_entities() {
        assert_eq!(
            html_image_or_link(r#"<a href="https://exemplo.com/pagina"><img src="https://exemplo.com/foto.jpg?a=1&amp;b=2" alt="x"></a>"#).as_deref(),
            Some("https://exemplo.com/foto.jpg?a=1&b=2"));
        assert_eq!(
            html_image_or_link(r#"<img srcset="https://exemplo.com/pequena.jpg 320w, https://exemplo.com/grande.jpg 1024w">"#).as_deref(),
            Some("https://exemplo.com/pequena.jpg"));
        assert_eq!(
            html_image_or_link(r#"<a href='https://exemplo.com/arquivo.zip'>baixar</a>"#).as_deref(),
            Some("https://exemplo.com/arquivo.zip"));
        assert_eq!(html_image_or_link("<p>sem imagem nem link</p>"), None);
    }

    #[test]
    fn moz_url_utf16_and_image_bytes() {
        let mut data = Vec::new();
        for u in "https://exemplo.com/foto.png\nFoto".encode_utf16() { data.extend_from_slice(&u.to_le_bytes()); }
        assert_eq!(browser_uri("text/x-moz-url", &data).as_deref(), Some("https://exemplo.com/foto.png"));
        assert_eq!(browser_uri("image/png", b"hello").as_deref(), Some("data:image/png;base64,aGVsbG8="));
        assert_eq!(browser_uri("text/html", b"<p>nada</p>"), None);
    }
}

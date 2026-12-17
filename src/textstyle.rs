// Estilo do texto: fonte, estilo, tamanhos por área e máximo de linhas dos nomes (Preferências ▸ Aparência).
// Tudo vira CSS de usuário (um provedor só, recriado a cada mudança) e as legendas dos ícones ganham quebra de linha.
use crate::{i18n::tr, settings::Settings};
use gtk::{gdk, glib, pango, prelude::*};
use std::{cell::{Cell, RefCell}, rc::Rc};

thread_local! {
    static PROVIDER: gtk::CssProvider = gtk::CssProvider::new();
    static ATTACHED: Cell<bool> = const { Cell::new(false) };
    static LINES: Cell<u32> = const { Cell::new(3) };
    static LABELS: RefCell<Vec<glib::WeakRef<gtk::Label>>> = const { RefCell::new(Vec::new()) };
}

// "Bold Italic" -> (700, italic). Reconhece os nomes comuns de estilo.
pub fn parse_style(name: &str) -> (u32, bool) {
    let n = name.to_lowercase();
    let italic = n.contains("italic") || n.contains("oblique") || n.contains("itálico");
    let w = [("extra black", 950), ("ultra black", 950), ("extralight", 200), ("extra light", 200), ("ultralight", 200), ("ultra light", 200), ("extrabold", 800), ("extra bold", 800), ("ultrabold", 800), ("ultra bold", 800), ("semibold", 600), ("semi bold", 600), ("demibold", 600), ("demi bold", 600), ("thin", 100), ("hairline", 100), ("light", 300), ("medium", 500), ("heavy", 900), ("black", 900), ("bold", 700)]
        .iter().find(|(k, _)| n.contains(k)).map_or(400, |(_, w)| *w);
    (w, italic)
}

fn css(cfg: &Settings) -> String {
    let mut base = String::new();
    if !cfg.text_font.is_empty() { base.push_str(&format!("font-family: \"{}\"; ", cfg.text_font.replace('"', ""))); }
    if !cfg.text_style.is_empty() {
        let (w, it) = parse_style(&cfg.text_style);
        base.push_str(&format!("font-weight: {w}; font-style: {}; ", if it { "italic" } else { "normal" }));
    }
    if cfg.text_size > 0.0 { base.push_str(&format!("font-size: {}pt; ", cfg.text_size)); }
    let mut out = String::from(".gv-pinned { font-weight: 700; }\n.gv-group-chip { background: rgba(53,132,228,0.92); color: #fff; border-radius: 6px; padding: 1px 8px; margin: 3px; font-weight: 700; font-size: smaller; }\n.heading { font-weight: 700; }\n"); // itens fixados
    if !base.is_empty() { out.push_str(&format!("* {{ {base} }}\n")); }
    for (class, size) in [("gv-t-side", cfg.size_side), ("gv-t-menu", cfg.size_menu), ("gv-t-icons", cfg.size_icons)] {
        if size > 0.0 { out.push_str(&format!(".{class}, .{class} * {{ font-size: {size}pt; }}\n")); }
    }
    // os menus abertos pela barra de menus são popovers separados
    if cfg.size_menu > 0.0 { out.push_str(&format!("popover.menu modelbutton, popover.menu label {{ font-size: {}pt; }}\n", cfg.size_menu)); }
    out
}

// Reserva a altura de `lines` linhas na legenda. Sem isso a altura medida pelo GridView (feita com outra largura)
// não bate com a final e o texto vaza da célula/seleção. "Ilimitado" (0) usa a altura natural.
fn fit_height(l: &gtk::Label, lines: u32) {
    if lines == 0 { l.set_height_request(-1); return; }
    let (_, lh) = l.create_pango_layout(Some("Ag")).pixel_size();
    l.set_height_request(lh.max(1) * lines as i32 + 2);
}

fn configure(l: &gtk::Label, lines: u32) {
    l.set_justify(gtk::Justification::Center);
    if lines == 1 {
        l.set_wrap(false);
        l.set_lines(1);
        l.set_ellipsize(pango::EllipsizeMode::Middle);
    } else {
        l.set_wrap(true);
        l.set_wrap_mode(pango::WrapMode::WordChar);
        l.set_lines(if lines == 0 { -1 } else { lines as i32 });
        l.set_ellipsize(if lines == 0 { pango::EllipsizeMode::None } else { pango::EllipsizeMode::End });
    }
    fit_height(l, lines);
    // a fonte só vale depois que o estilo é resolvido: recalcula logo em seguida
    let w = l.downgrade();
    glib::timeout_add_local_once(std::time::Duration::from_millis(120), move || { if let Some(l) = w.upgrade() { fit_height(&l, lines); } });
}

// Legenda de ícone da grade: segue a configuração de máximo de linhas.
pub fn style_label(l: &gtk::Label) {
    LABELS.with(|v| v.borrow_mut().push(l.downgrade()));
    configure(l, LINES.with(|x| x.get()));
    // a fonte do usuário só vale depois que a legenda entra na janela: recalcula a altura ao aparecer
    l.connect_map(|l| fit_height(l, LINES.with(|x| x.get())));
}

pub fn apply(cfg: &Settings) {
    let Some(display) = gdk::Display::default() else { return };
    PROVIDER.with(|p| {
        p.load_from_string(&css(cfg));
        if !ATTACHED.with(|a| a.replace(true)) { gtk::style_context_add_provider_for_display(&display, p, gtk::STYLE_PROVIDER_PRIORITY_USER); }
    });
    LINES.with(|x| x.set(cfg.text_lines));
    LABELS.with(|v| {
        v.borrow_mut().retain(|w| w.upgrade().is_some());
        for l in v.borrow().iter().filter_map(|w| w.upgrade()) { configure(&l, cfg.text_lines); l.queue_resize(); }
    });
}

// ---------------------------------------------------------------- preferências

type Cfg = Rc<RefCell<Settings>>;

fn faces_of(ctx: &pango::Context, family: &str) -> Vec<String> {
    let std: Vec<String> = ["Light", "Regular", "Medium", "SemiBold", "Bold", "Italic", "Bold Italic"].iter().map(|s| s.to_string()).collect();
    if family.is_empty() { return std; }
    let Some(map) = ctx.font_map() else { return std };
    let Some(fam) = map.list_families().into_iter().find(|f| f.name() == family) else { return std };
    let v: Vec<String> = fam.list_faces().into_iter().map(|f| f.face_name().to_string()).collect();
    if v.is_empty() { std } else { v }
}

// Caixa com lista de valores prontos em que também dá para digitar. `commit` recebe o texto confirmado.
#[allow(deprecated)]
fn combo(items: &[String], current: &str, commit: Rc<dyn Fn(&str)>) -> gtk::ComboBoxText {
    let c = gtk::ComboBoxText::with_entry();
    for i in items { c.append_text(i); }
    if let Some(e) = c.child().and_downcast::<gtk::Entry>() {
        e.set_text(current);
        e.set_width_chars(10);
        let (cm, cc) = (commit.clone(), c.clone());
        e.connect_activate(move |e| cm(&e.text()));
        let _ = cc;
        let focus = gtk::EventControllerFocus::new();
        let (cm, e2) = (commit.clone(), e.clone());
        focus.connect_leave(move |_| cm(&e2.text()));
        e.add_controller(focus);
    }
    let cm = commit;
    c.connect_changed(move |c| { if c.active().is_some() { if let Some(t) = c.active_text() { cm(&t); } } });
    c
}

#[allow(deprecated)]
pub fn section(cfg: &Cfg, ctx_widget: &impl IsA<gtk::Widget>) -> gtk::Box {
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).build();
    let ctx = ctx_widget.as_ref().pango_context();
    let save = { let c = cfg.clone(); Rc::new(move || { let d = c.borrow(); d.save(); apply(&d); }) };

    // --- Fonte / Estilo / Tamanho
    let sys = tr("system_font");
    let mut fams: Vec<String> = ctx.font_map().map(|m| m.list_families().into_iter().map(|f| f.name().to_string()).collect()).unwrap_or_default();
    fams.sort_by_key(|f| f.to_lowercase());
    let mut all = vec![sys.clone()];
    all.extend(fams);
    let model = gtk::StringList::new(&all.iter().map(|s| s.as_str()).collect::<Vec<_>>());
    let font_dd = gtk::DropDown::new(Some(model), gtk::Expression::NONE);
    font_dd.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), gtk::Expression::NONE, "string")));
    font_dd.set_enable_search(true);
    font_dd.set_hexpand(true);
    // cada fonte aparece escrita com ela mesma
    let f = gtk::SignalListItemFactory::new();
    f.connect_setup(|_, it| { let l = gtk::Label::builder().xalign(0.0).margin_start(4).margin_end(4).build(); it.downcast_ref::<gtk::ListItem>().unwrap().set_child(Some(&l)); });
    {
        let sys = sys.clone();
        f.connect_bind(move |_, it| {
            let it = it.downcast_ref::<gtk::ListItem>().unwrap();
            let (Some(l), Some(s)) = (it.child().and_downcast::<gtk::Label>(), it.item().and_downcast::<gtk::StringObject>()) else { return };
            let name = s.string();
            l.set_label(&name);
            let attrs = pango::AttrList::new();
            if name != sys { attrs.insert(pango::AttrFontDesc::new(&pango::FontDescription::from_string(&name))); }
            l.set_attributes(Some(&attrs));
        });
    }
    font_dd.set_list_factory(Some(&f));
    let cur = cfg.borrow().text_font.clone();
    if let Some(i) = all.iter().position(|n| *n == cur && !cur.is_empty()) { font_dd.set_selected(i as u32); }

    let style_dd = gtk::DropDown::from_strings(&[]);
    let fill_styles = {
        let (style_dd, ctx, cfg) = (style_dd.clone(), ctx.clone(), cfg.clone());
        Rc::new(move || {
            let fam = cfg.borrow().text_font.clone();
            let mut opts = vec![tr("text_default")];
            opts.extend(faces_of(&ctx, &fam));
            style_dd.set_model(Some(&gtk::StringList::new(&opts.iter().map(|s| s.as_str()).collect::<Vec<_>>())));
            let cs = cfg.borrow().text_style.clone();
            style_dd.set_selected(opts.iter().position(|o| *o == cs && !cs.is_empty()).unwrap_or(0) as u32);
        })
    };
    fill_styles();
    {
        let (cfg, save, fill, sys, all) = (cfg.clone(), save.clone(), fill_styles.clone(), sys.clone(), all.clone());
        font_dd.connect_selected_notify(move |d| {
            let name = all.get(d.selected() as usize).cloned().unwrap_or_default();
            { let mut c = cfg.borrow_mut(); c.text_font = if name == sys { String::new() } else { name }; c.text_style.clear(); }
            fill();
            save();
        });
    }
    {
        let (cfg, save) = (cfg.clone(), save.clone());
        style_dd.connect_selected_notify(move |d| {
            if d.selected() == 0 && cfg.borrow().text_style.is_empty() { return; }
            let name = d.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string().to_string()).unwrap_or_default();
            cfg.borrow_mut().text_style = if d.selected() == 0 { String::new() } else { name };
            save();
        });
    }

    let sizes: Vec<String> = ["8", "9", "10", "11", "12", "13", "14", "16", "18", "20", "24"].iter().map(|s| s.to_string()).collect();
    let size_text = |v: f32| if v > 0.0 { format!("{v}") } else { tr("text_default") };
    let parse_size = |t: &str| -> f32 { t.trim().replace(',', ".").parse::<f32>().ok().map_or(0.0, |v| v.clamp(6.0, 72.0)) };
    let size_combo = |get: fn(&Settings) -> f32, set: fn(&mut Settings, f32)| -> gtk::ComboBoxText {
        let mut items = vec![tr("text_default")];
        items.extend(sizes.clone());
        let (cfg, save) = (cfg.clone(), save.clone());
        let cur = size_text(get(&cfg.borrow()));
        combo(&items, &cur, Rc::new(move |t| { let v = parse_size(t); if get(&cfg.borrow()) != v { set(&mut cfg.borrow_mut(), v); save(); } }))
    };

    let grid = gtk::Grid::builder().column_spacing(10).row_spacing(8).build();
    let lbl = |t: String| gtk::Label::builder().label(t).xalign(0.0).build();
    grid.attach(&lbl(tr("font_label")), 0, 0, 1, 1);
    grid.attach(&font_dd, 1, 0, 1, 1);
    grid.attach(&lbl(tr("font_style_label")), 2, 0, 1, 1);
    grid.attach(&style_dd, 3, 0, 1, 1);
    grid.attach(&lbl(tr("font_size_label")), 4, 0, 1, 1);
    grid.attach(&size_combo(|s| s.text_size, |s, v| s.text_size = v), 5, 0, 1, 1);

    // --- máximo de linhas
    let mut line_items = vec![tr("unlimited")];
    line_items.extend((1..=5).map(|n| n.to_string()));
    let cur_lines = { let n = cfg.borrow().text_lines; if n == 0 { tr("unlimited") } else { n.to_string() } };
    let lines_combo = {
        let (cfg, save) = (cfg.clone(), save.clone());
        combo(&line_items, &cur_lines, Rc::new(move |t| {
            let v = t.trim().parse::<u32>().map_or(if t.trim().is_empty() || t.trim() == tr("unlimited") { 0 } else { cfg.borrow().text_lines }, |n| n.clamp(1, 20));
            if cfg.borrow().text_lines != v { cfg.borrow_mut().text_lines = v; save(); }
        }))
    };
    grid.attach(&lbl(tr("max_lines")), 0, 1, 1, 1);
    grid.attach(&lines_combo, 1, 1, 1, 1);
    root.append(&grid);

    // --- tamanhos por área
    let h = gtk::Label::builder().label(tr("font_size_label")).xalign(0.0).margin_top(6).build();
    h.add_css_class("heading");
    root.append(&h);
    let g2 = gtk::Grid::builder().column_spacing(10).row_spacing(8).margin_start(12).build();
    g2.attach(&lbl(tr("size_sidebar")), 0, 0, 1, 1);
    g2.attach(&size_combo(|s| s.size_side, |s, v| s.size_side = v), 1, 0, 1, 1);
    g2.attach(&lbl(tr("size_menubar")), 0, 1, 1, 1);
    g2.attach(&size_combo(|s| s.size_menu, |s, v| s.size_menu = v), 1, 1, 1, 1);
    g2.attach(&lbl(tr("size_icons")), 0, 2, 1, 1);
    g2.attach(&size_combo(|s| s.size_icons, |s, v| s.size_icons = v), 1, 2, 1, 1);
    root.append(&g2);
    root
}

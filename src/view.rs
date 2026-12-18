// Fábricas das views (GridView/ColumnView), menu de contexto dos itens e colunas.
use crate::{actions::Action, icon::FileIcon, menu};
use std::{cell::RefCell, rc::Rc};
use gtk::{gdk, gio, glib, pango, prelude::*};

// Exibir ▸ "Texto ao lado dos ícones": nome à direita do ícone na grade (como no Nemo).
pub static TEXT_BESIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// Tamanho das células por modo (Exibir ▸ Tamanho das células): [largura, altura] x
// [ícones, compacto, lista, texto ao lado]. 0 = automático (zoom/tema); valor definido vence o tema.
static CELL: std::sync::Mutex<[i32; 8]> = std::sync::Mutex::new([0; 8]);
pub fn set_cell_sizes(c: &crate::settings::Settings) {
    *CELL.lock().unwrap() = [c.cell_w_icons, c.cell_h_icons, c.cell_w_compact, c.cell_h_compact,
        c.cell_w_list, c.cell_h_list, c.cell_w_beside, c.cell_h_beside];
}
fn cell_size(mode: usize) -> (i32, i32) {
    let c = CELL.lock().unwrap();
    (c[mode * 2], c[mode * 2 + 1])
}
fn apply_cell_size(cell: &gtk::Box, mode: usize) {
    let (w, h) = cell_size(mode);
    if w >= 64 { cell.set_width_request(w); }
    if h >= 40 { cell.set_height_request(h); }
}

// Clique duplo no nome (quando a preferência está ligada) renomeia em vez de abrir: o gesto no rótulo
// marca este instante e a abertura ignora o clique que vem logo em seguida.
static SUPPRESS_OPEN: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
pub fn suppress_open_now() {
    SUPPRESS_OPEN.store(glib::monotonic_time(), std::sync::atomic::Ordering::Relaxed);
}
pub fn open_suppressed() -> bool {
    let t = SUPPRESS_OPEN.load(std::sync::atomic::Ordering::Relaxed);
    t > 0 && glib::monotonic_time() - t < 600_000
}

// Gesto no rótulo do nome: clique duplo renomeia (se a preferência estiver ligada).
fn rename_on_label(label: &gtk::Label) {
    let g = gtk::GestureClick::builder().button(1).build();
    let weak = label.downgrade();
    g.connect_pressed(move |_, n, _, _| {
        if n == 2 && crate::settings::Settings::load().rename_on_double_click_name {
            suppress_open_now();
            if let Some(l) = weak.upgrade() {
                let l2 = l.clone();
                glib::idle_add_local_once(move || { let _ = l2.activate_action("win.rename", None); });
            }
        }
    });
    label.add_controller(g);
}

pub const ATTRS: &str = "standard::name,standard::display-name,standard::type,standard::icon,standard::size,standard::content-type,access::can-execute,standard::is-symlink,thumbnail::path,thumbnail::is-valid,time::modified,time::created,time::access,owner::user,owner::group,unix::mode,standard::symlink-target,metadata::custom-icon,metadata::emblems";

pub fn install_menu(cell: &gtk::Box, icon: &FileIcon, sel: &gtk::MultiSelection, acts: &Rc<RefCell<Vec<Action>>>) {
    // arrastar e soltar: o item é origem de arrasto e, se for pasta, também destino
    crate::filednd::install_source(cell, icon, sel);
    {
        let ic = icon.downgrade();
        crate::filednd::install_target(cell, Rc::new(move || {
            let info = ic.upgrade()?.info()?;
            if info.file_type() != gio::FileType::Directory { return None; }
            info.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path())
        }), true);
    }
    let group = gio::SimpleActionGroup::new();
    let c = gio::SimpleAction::new("color", Some(glib::VariantTy::STRING));
    let ic = icon.clone();
    c.connect_activate(move |_, p| {
        ic.set_tint(p.and_then(|p| p.get::<String>()).filter(|v| v != "default").and_then(|v| v.parse::<f32>().ok()).map(|h| (h, 0.0)));
    });
    group.add_action(&c);
    let current: Rc<RefCell<Vec<gio::FileInfo>>> = Rc::default();
    let na = gio::SimpleAction::new("na", Some(glib::VariantTy::UINT32));
    {
        let (acts, cur) = (acts.clone(), current.clone());
        na.connect_activate(move |_, p| {
            if let Some(i) = p.and_then(|p| p.get::<u32>()) {
                if let Some(a) = acts.borrow().get(i as usize) { a.run(&cur.borrow()); }
            }
        });
    }
    group.add_action(&na);

    let hue_pop = gtk::Popover::new();
    hue_pop.set_parent(cell);
    let hp2 = hue_pop.clone();
    cell.connect_destroy(move |_| hp2.unparent());
    let hbox = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8)
        .margin_start(10).margin_end(10).margin_top(10).margin_bottom(10).build();
    let hlabel = gtk::Label::builder().label(&crate::i18n::tr("folder_color")).xalign(0.0).build();
    let hadj = gtk::Adjustment::new(0.0, 0.0, 360.0, 1.0, 15.0, 0.0);
    let hscale = hue_scale(&hadj);
    let badj = gtk::Adjustment::new(0.0, -100.0, 100.0, 1.0, 10.0, 0.0);
    let bscale = bright_scale(&badj);
    let def_btn = gtk::Button::with_label(&crate::i18n::tr("theme_default"));
    hbox.append(&hlabel);
    hbox.append(&gtk::Label::builder().label(&crate::i18n::tr("hue_label")).xalign(0.0).css_classes(["dim-label"]).build());
    hbox.append(&hscale);
    hbox.append(&gtk::Label::builder().label(&crate::i18n::tr("bright_label")).xalign(0.0).css_classes(["dim-label"]).build());
    hbox.append(&bscale);
    hbox.append(&def_btn);
    hue_pop.set_child(Some(&hbox));
    // os dois sliders mexem na mesma cor; `busy` evita regravar enquanto o popover só carrega os valores atuais
    let busy = Rc::new(std::cell::Cell::new(false));
    for adj in [&hadj, &badj] {
        let (ic, h, b, busy) = (icon.clone(), hadj.clone(), badj.clone(), busy.clone());
        adj.connect_value_changed(move |_| {
            if busy.get() { return; }
            ic.set_tint(Some((h.value() as i32 as f32, b.value() as i32 as f32)));
        });
    }
    {
        let (ic, hp, h, b) = (icon.clone(), hue_pop.clone(), hadj.clone(), badj.clone());
        def_btn.connect_clicked(move |_| {
            h.set_value(0.0);
            b.set_value(0.0);
            ic.set_tint(None);
            hp.popdown();
        });
    }
    let hs_act = gio::SimpleAction::new("hue-slider", None);
    {
        let (hp, ic, a, bj, hs, busy) = (hue_pop.clone(), icon.clone(), hadj.clone(), badj.clone(), hscale.clone(), busy.clone());
        hs_act.connect_activate(move |_, _| {
            sync_hue_class(&hs);
            let num = |k: &str| ic.info().and_then(|i| i.attribute_string(k)).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
            busy.set(true);
            a.set_value(num("custom::hue"));
            bj.set_value(num("custom::bright"));
            busy.set(false);
            hp.popup();
        });
    }
    group.add_action(&hs_act);

    cell.insert_action_group("item", Some(&group));

    let pop = crate::ctxmenu::new_popover(cell);
    let p2 = pop.clone();
    cell.connect_destroy(move |_| p2.unparent());
    let click = gtk::GestureClick::builder().button(3).build();
    let (sel, acts, icon) = (sel.clone(), acts.clone(), icon.clone());
    click.connect_pressed(move |_, _, x, y| {
        // alvo: a seleção, se o item clicado faz parte dela; senão, só o item clicado (que passa a ficar selecionado)
        let bits = sel.selection();
        let mut files: Vec<gio::FileInfo> = (0..bits.size() as u32)
            .filter_map(|n| sel.item(bits.nth(n)).and_downcast::<gio::FileInfo>()).collect();
        if let Some(me) = icon.info() { if !files.contains(&me) { if let Some(pos) = crate::icon::position_of(&sel, &me) { sel.select_item(pos, true); } files = vec![me]; } }
        crate::ctxmenu::set_sections(&pop, menu::build(&files, &acts.borrow()));
        *current.borrow_mut() = files;
        pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        pop.popup();
    });
    cell.add_controller(click);
}

// A célula fica dentro de um ShapedBin (área "selection"); devolve a célula real.
fn cell_of(item: &gtk::ListItem) -> Option<gtk::Widget> {
    let c = item.child().and_downcast::<crate::corners::ShapedBin>().and_then(|b| b.content())?;
    // na grade e no modo compacto a célula vem dentro de um Overlay (rótulo do grupo)
    match c.downcast_ref::<gtk::Overlay>() { Some(o) => o.child(), None => Some(c) }
}

// Rótulo do grupo (grade e compacto): o GridView não tem seções, então o primeiro item de cada grupo leva um rótulo
// sobreposto no canto. Em listas o agrupamento usa cabeçalhos de verdade (ColumnView).
fn with_group_chip(cell: &gtk::Box) -> gtk::Overlay {
    let chip = gtk::Label::builder().halign(gtk::Align::Start).valign(gtk::Align::Start).visible(false).can_target(false)
        .ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(14).build();
    chip.add_css_class("gv-group-chip");
    let o = gtk::Overlay::new();
    o.set_child(Some(cell));
    o.add_overlay(&chip);
    o
}

fn update_group_chip(item: &gtk::ListItem, info: &gio::FileInfo, sel: &gtk::MultiSelection, sctl: &crate::sorting::SortCtl) {
    use gtk::prelude::SectionModelExt;
    let Some(chip) = item.child().and_downcast::<crate::corners::ShapedBin>().and_then(|b| b.content())
        .and_downcast::<gtk::Overlay>().and_then(|o| o.last_child()).and_downcast::<gtk::Label>() else { return };
    let role = sctl.grouping_role();
    let first = role.is_some() && sel.section(item.position()).0 == item.position();
    chip.set_visible(first);
    if let (true, Some(r)) = (first, role) { let l = crate::sorting::group_label(&r, info); chip.set_tooltip_text(Some(&l)); chip.set_label(&l); }
}

// Envolve a célula para o realce de seleção poder ter forma própria.
fn wrap_cell(item: &gtk::ListItem, cell: &impl IsA<gtk::Widget>) {
    let bin = crate::corners::ShapedBin::new(cell, "selection");
    let w = bin.downgrade();
    item.connect_selected_notify(move |i| { if let Some(b) = w.upgrade() { b.set_selected(i.is_selected()); } });
    // a posição muda sem religar a célula quando o filtro entra/sai ou itens são inseridos/removidos;
    // sem acompanhar, o ícone guarda a posição velha e arrastar/rubberband mexem no item errado
    let w = bin.downgrade();
    item.connect_position_notify(move |i| {
        if i.position() == gtk::INVALID_LIST_POSITION { return; }
        if let Some(icon) = w.upgrade().and_then(|b| crate::icon::find_icon(b.upcast_ref())) { icon.set_pos(i.position()); }
    });
    item.set_child(Some(&bin));
}

pub fn grid_factory(zoom: &gtk::Adjustment, hue: &gtk::Adjustment, sel: &gtk::MultiSelection, acts: &Rc<RefCell<Vec<Action>>>, sctl: &Rc<crate::sorting::SortCtl>) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    let (zoom, hue, sel0, sel, acts, sctl) = (zoom.clone(), hue.clone(), sel.clone(), sel.clone(), acts.clone(), sctl.clone());
    f.connect_setup(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let beside = TEXT_BESIDE.load(std::sync::atomic::Ordering::Relaxed);
        let icon = FileIcon::new(&zoom, &hue);
        icon.set_halign(gtk::Align::Center); // o mosaico fica no tamanho do ícone, não da célula
        if beside { icon.set_valign(gtk::Align::Center); }
        let label = if beside {
            gtk::Label::builder().ellipsize(pango::EllipsizeMode::Middle).width_chars(16).max_width_chars(16).xalign(0.0).valign(gtk::Align::Center).hexpand(true).build()
        } else {
            gtk::Label::builder().ellipsize(pango::EllipsizeMode::Middle).max_width_chars(14).justify(gtk::Justification::Center).build()
        };
        crate::textstyle::style_label(&label);
        if beside { label.set_justify(gtk::Justification::Left); }
        rename_on_label(&label);
        let cell = gtk::Box::builder()
            .orientation(if beside { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical })
            .spacing(if beside { 8 } else { 4 })
            .margin_start(6).margin_end(6).margin_top(6).margin_bottom(6).build();
        // largura da célula acompanha o zoom: o GridView recalcula as colunas ao mexer no slider
        // (com o texto ao lado, sobra espaço para o nome à direita do ícone)
        let extra = if beside { 170 } else { 28 };
        let mode = if beside { 3 } else { 0 };
        cell.set_width_request(zoom.value() as i32 + extra);
        apply_cell_size(&cell, mode);
        let cw = cell.downgrade();
        zoom.connect_value_changed(move |z| {
            if let Some(c) = cw.upgrade() {
                if cell_size(mode).0 < 64 { c.set_width_request(z.value() as i32 + extra); }
            }
        });
        cell.append(&icon);
        cell.append(&label);
        install_menu(&cell, &icon, &sel, &acts);
        wrap_cell(item, &with_group_chip(&cell));
    });
    f.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let info = item.item().and_downcast::<gio::FileInfo>().unwrap();
        let icon = cell_of(item).and_then(|c| c.first_child()).and_downcast::<FileIcon>().unwrap();
        { let l = icon.next_sibling().and_downcast::<gtk::Label>().unwrap(); l.set_label(&info.display_name()); crate::pins::style(&l, &info); }
        icon.set_pos(item.position());
        icon.bind_info(&info);
        update_group_chip(item, &info, &sel0, &sctl);
    });
    f.connect_unbind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        if let Some(icon) = cell_of(item).and_then(|c| c.first_child()).and_downcast::<FileIcon>() { icon.cancel(); }
    });
    f
}


pub fn compact_factory(zoom: &gtk::Adjustment, hue: &gtk::Adjustment, sel: &gtk::MultiSelection, acts: &Rc<RefCell<Vec<Action>>>, sctl: &Rc<crate::sorting::SortCtl>) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    let (zoom, hue, sel0, sel, acts, sctl) = (zoom.clone(), hue.clone(), sel.clone(), sel.clone(), acts.clone(), sctl.clone());
    f.connect_setup(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let icon = FileIcon::new_compact(&zoom, &hue);
        icon.set_size_request(28, 28);
        icon.set_valign(gtk::Align::Center);
        let label = gtk::Label::builder()
            .xalign(0.0)
            .width_chars(18)
            .max_width_chars(36)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        rename_on_label(&label);
        let cell = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_start(8)
            .margin_end(12)
            .margin_top(4)
            .margin_bottom(4)
            .build();
        apply_cell_size(&cell, 1);
        cell.append(&icon);
        cell.append(&label);
        install_menu(&cell, &icon, &sel, &acts);
        wrap_cell(item, &with_group_chip(&cell));
    });
    f.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let info = item.item().and_downcast::<gio::FileInfo>().unwrap();
        update_group_chip(item, &info, &sel0, &sctl);
        let hidden = info.display_name().starts_with('.');
        if let Some(ch) = cell_of(item) { ch.set_opacity(if hidden { 0.5 } else { 1.0 }); }
        if let Some(b) = item.child().and_downcast::<crate::corners::ShapedBin>() { b.set_selected(item.is_selected()); }
        let icon = cell_of(item).and_then(|c| c.first_child()).and_downcast::<FileIcon>().unwrap();
        { let l = icon.next_sibling().and_downcast::<gtk::Label>().unwrap(); l.set_label(&info.display_name()); crate::pins::style(&l, &info); }
        icon.set_pos(item.position());
        icon.bind_info(&info);
    });
    f.connect_unbind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        if let Some(icon) = cell_of(item).and_then(|c| c.first_child()).and_downcast::<FileIcon>() { icon.cancel(); }
    });
    f
}


pub fn hidden_last_sorter(enabled: Rc<std::cell::Cell<bool>>) -> gtk::CustomSorter {
    gtk::CustomSorter::new(move |a, b| {
        if !enabled.get() {
            return gtk::Ordering::Equal;
        }
        let ha = a.downcast_ref::<gio::FileInfo>().map_or(false, |i| i.display_name().starts_with('.'));
        let hb = b.downcast_ref::<gio::FileInfo>().map_or(false, |i| i.display_name().starts_with('.'));
        match (ha, hb) {
            (false, true) => gtk::Ordering::Smaller,
            (true, false) => gtk::Ordering::Larger,
            _ => gtk::Ordering::Equal,
        }
    })
}

pub fn name_sorter() -> gtk::CustomSorter {
    gtk::CustomSorter::new(|a, b| {
        let n = |o: &glib::Object| o.downcast_ref::<gio::FileInfo>().map(|i| i.display_name().to_string()).unwrap_or_default();
        crate::sorting::cmp_name(&n(a), &n(b)).into()
    })
}

// Itens visíveis dentro de uma pasta (ignora os ocultos, como a lista).
fn item_count(p: &std::path::Path) -> usize {
    std::fs::read_dir(p).map(|rd| rd.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).count()).unwrap_or(0)
}

fn count_text(n: usize) -> String { crate::i18n::trn("items", n as u64) }

// Para ordenar por tamanho: arquivos pelo tamanho; pastas pelo número de itens (já calculado, senão 0).
fn size_key(i: &gio::FileInfo) -> i64 {
    if i.file_type() == gio::FileType::Directory {
        i.attribute_string("custom::count").and_then(|s| s.parse().ok()).unwrap_or(0)
    } else { i.size() }
}

fn column(title: &str, f: gtk::SignalListItemFactory, width: i32, sorter: gtk::CustomSorter) -> gtk::ColumnViewColumn {
    let c = gtk::ColumnViewColumn::new(Some(title), Some(f));
    c.set_fixed_width(width);
    c.set_resizable(true);
    c.set_sorter(Some(&sorter)); // cabeçalho clicável, com seta de ascendente/descendente
    c
}

fn label_factory(bind: impl Fn(&gio::FileInfo, &gtk::Label, &gtk::ListItem) + 'static) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    f.connect_setup(|_, i| {
        let l = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        i.downcast_ref::<gtk::ListItem>().unwrap().set_child(Some(&l));
    });
    f.connect_bind(move |_, i| {
        let li = i.downcast_ref::<gtk::ListItem>().unwrap();
        let (Some(info), Some(label)) = (li.item().and_downcast::<gio::FileInfo>(), li.child().and_downcast::<gtk::Label>()) else { return };
        bind(&info, &label, li);
    });
    f
}

pub fn name_column(zoom: &gtk::Adjustment, hue: &gtk::Adjustment, sel: &gtk::MultiSelection, acts: &Rc<RefCell<Vec<Action>>>) -> gtk::ColumnViewColumn {
    let f = gtk::SignalListItemFactory::new();
    let (zoom, hue, sel, acts) = (zoom.clone(), hue.clone(), sel.clone(), acts.clone());
    f.connect_setup(move |_, i| {
        let b = gtk::Box::builder().spacing(8).build();
        let icon = FileIcon::new_list(&zoom, &hue);
        icon.set_valign(gtk::Align::Center);
        b.append(&icon);
        let name_label = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        rename_on_label(&name_label);
        b.append(&name_label);
        let (_, h) = cell_size(2);
        if h >= 40 { b.set_height_request(h); }
        // como na grade e no compacto: arrastar o item, soltar sobre pasta e menu de contexto.
        // Sem isto a visão em lista não tinha drag-and-drop nenhum (parecia "desabilitado" ao filtrar).
        install_menu(&b, &icon, &sel, &acts);
        let item = i.downcast_ref::<gtk::ListItem>().unwrap();
        let ic = icon.downgrade();
        item.connect_position_notify(move |i| {
            if i.position() != gtk::INVALID_LIST_POSITION {
                if let Some(icon) = ic.upgrade() { icon.set_pos(i.position()); }
            }
        });
        item.set_child(Some(&b));
    });
    f.connect_bind(|_, i| {
        let i = i.downcast_ref::<gtk::ListItem>().unwrap();
        let info = i.item().and_downcast::<gio::FileInfo>().unwrap();
        let icon = i.child().and_then(|c| c.first_child()).and_downcast::<FileIcon>().unwrap();
        { let l = icon.next_sibling().and_downcast::<gtk::Label>().unwrap(); l.set_label(&info.display_name()); crate::pins::style(&l, &info); }
        icon.set_pos(i.position());
        icon.bind_info(&info);
    });
    f.connect_unbind(|_, i| {
        let i = i.downcast_ref::<gtk::ListItem>().unwrap();
        if let Some(icon) = i.child().and_then(|c| c.first_child()).and_downcast::<FileIcon>() { icon.cancel(); }
    });
    let (w, _) = cell_size(2);
    column(&crate::i18n::tr("col_name"), f, if w >= 64 { w } else { 380 }, name_sorter())
}

// Arquivos: tamanho. Pastas: quantos itens há dentro (contados em segundo plano, só das linhas visíveis).
pub fn size_column() -> gtk::ColumnViewColumn {
    let f = label_factory(|info, label, li| {
        if info.file_type() != gio::FileType::Directory {
            label.set_label(&glib::format_size_full(info.size().max(0) as u64, glib::FormatSizeFlags::IEC_UNITS));
            return;
        }
        if let Some(n) = info.attribute_string("custom::count").and_then(|s| s.parse::<usize>().ok()) {
            label.set_label(&count_text(n));
            return;
        }
        label.set_label("…");
        let Some(path) = info.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path()) else { return };
        let (info, label, li) = (info.clone(), label.clone(), li.clone());
        glib::spawn_future_local(async move {
            let Ok(n) = gio::spawn_blocking(move || item_count(&path)).await else { return };
            info.set_attribute_string("custom::count", &n.to_string());
            if li.item().map_or(false, |o| o == *info.upcast_ref::<glib::Object>()) { label.set_label(&count_text(n)); }
        });
    });
    let sorter = gtk::CustomSorter::new(|a, b| {
        let k = |o: &glib::Object| o.downcast_ref::<gio::FileInfo>().map_or(0, size_key);
        k(a).cmp(&k(b)).into()
    });
    column(&crate::i18n::tr("col_size"), f, 110, sorter)
}

pub fn modified_column() -> gtk::ColumnViewColumn {
    let f = label_factory(|info, label, _| {
        let t = crate::i18n::format_date(info.modification_date_time());
        label.set_label(&t);
    });
    let sorter = gtk::CustomSorter::new(|a, b| {
        let k = |o: &glib::Object| o.downcast_ref::<gio::FileInfo>().and_then(|i| i.modification_date_time()).map_or(0, |d| d.to_unix());
        k(a).cmp(&k(b)).into()
    });
    column(&crate::i18n::tr("col_modified"), f, 170, sorter)
}

// Clicar numa área vazia da view desmarca tudo (a view em si, ou a lista interna do ColumnView, é o alvo do clique).

fn empty_menu_sections() -> Vec<Vec<crate::ctxmenu::Entry>> {
    use crate::ctxmenu::Entry;
    let mk = |tr_key: &str, action: &str, ic: &[&str]| Entry::new(crate::i18n::tr(tr_key), menu::icon_for(ic), action);
    let plug: Vec<Entry> = crate::plugins::menu_entries(crate::plugins::Place::Background, &crate::plugins::Sel::new(vec![]), crate::plugins::current_folder().as_deref(), true).into_iter().flatten().collect();
    let mut sections = vec![
        vec![mk("new_folder", "win.new-folder", &["folder-new"]), crate::menubar::new_document_entry()],
        vec![mk("paste", "win.paste", &["edit-paste"]), mk("mn_paste_link", "win.paste-link", &["insert-link", "emblem-symbolic-link"]), mk("open_terminal", "win.open-terminal", &["utilities-terminal"])],
        vec![mk("tip_hidden", "win.toggle-hidden", &["view-reveal"]), mk("refresh", "win.refresh", &["view-refresh"]), mk("prefs", "win.prefs", &["preferences-system"])],
    ];
    if !plug.is_empty() { sections.insert(2, plug); }
    sections.insert(1, vec![crate::sorting::sort_menu(menu::icon_for(&["view-sort-ascending", "view-sort"]))]);
    sections
}

pub fn install_empty_context_menu(widget: &impl IsA<gtk::Widget>) {
    let w = widget.as_ref();
    let popover = crate::ctxmenu::new_popover(w);
    let pop_destroy = popover.clone();
    w.connect_destroy(move |_| pop_destroy.unparent());

    let gesture = gtk::GestureClick::builder()
        .button(3)
        .propagation_phase(gtk::PropagationPhase::Bubble)
        .build();
    let pop = popover.clone();
    gesture.connect_pressed(move |g, _n, x, y| {
        g.set_state(gtk::EventSequenceState::Claimed);
        crate::ctxmenu::set_sections(&pop, empty_menu_sections());
        pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        pop.popup();
    });
    w.add_controller(gesture);
}

pub fn unselect_on_empty(w: &impl IsA<gtk::Widget>, sel: &gtk::MultiSelection) {
    let w = w.as_ref();
    let (sel, weak) = (sel.clone(), w.downgrade());
    let click = gtk::GestureClick::builder().button(1).propagation_phase(gtk::PropagationPhase::Capture).build();
    let sel_click = sel.clone();
    click.connect_pressed(move |_, _, x, y| {
        let Some(w) = weak.upgrade() else { return };
        let empty = w.pick(x, y, gtk::PickFlags::DEFAULT).map_or(false, |p| matches!(p.css_name().as_str(), "gridview" | "listview" | "columnview"));
        if empty { sel_click.unselect_all(); }

    });
    w.add_controller(click);

    // Seleção em retângulo só começa em área vazia; em cima de um item o arrasto é de arquivos. A propriedade só pode
    // mudar com o mouse parado (sem botão apertado): mexer nela no meio de um clique derruba o GTK.
    let last = Rc::new(std::cell::Cell::new(true));
    let update = {
        let (weak, last) = (w.downgrade(), last.clone());
        Rc::new(move |x: f64, y: f64| {
            let Some(w) = weak.upgrade() else { return };
            let empty = w.pick(x, y, gtk::PickFlags::DEFAULT).map_or(false, |p| matches!(p.css_name().as_str(), "gridview" | "listview" | "columnview"));
            if empty != last.get() { last.set(empty); w.set_property("enable-rubberband", empty); }
        })
    };
    let motion = gtk::EventControllerMotion::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    {
        let update = update.clone();
        motion.connect_motion(move |m, x, y| {
            if m.current_event_state().contains(gdk::ModifierType::BUTTON1_MASK) { return; }
            update(x, y);
        });
    }
    w.add_controller(motion);

    // O movimento do mouse não é a única coisa que muda o que está sob ele: ao filtrar digitando, a barra de
    // pesquisa aparece e os itens refluiam sob um mouse parado — o estado guardado ficava velho (rubberband
    // ligado sobre um item) e o arrasto de arquivos virava seleção em retângulo, como se o drag-and-drop
    // estivesse desabilitado no modo de pesquisa. Por isso, quando os itens mudam, a área muda de tamanho ou
    // a rolagem anda, recalcula com a posição atual do ponteiro (sempre sem botão apertado).
    let recompute = {
        let (weak, update) = (w.downgrade(), update.clone());
        Rc::new(move || {
            let Some(w) = weak.upgrade() else { return };
            let Some(root) = w.ancestor(gtk::Window::static_type()).and_downcast::<gtk::Window>() else { return };
            let Some(surface) = w.native().and_then(|n| n.surface()) else { return };
            let Some(pointer) = w.display().default_seat().and_then(|s| s.pointer()) else { return };
            let (surf, x, y) = pointer.surface_at_position();
            if surf.as_ref() != Some(&surface) { return; }
            let Some(pt) = root.compute_point(&w, &gtk::graphene::Point::new(x as f32, y as f32)) else { return };
            let (wx, wy) = (pt.x() as f64, pt.y() as f64);
            if wx < 0.0 || wy < 0.0 || wx > w.width() as f64 || wy > w.height() as f64 { return; }
            update(wx, wy);
        })
    };
    {
        let recompute = recompute.clone();
        sel.connect_items_changed(move |_, _, _, _| {
            // no idle: o layout novo (itens filtrados, barra de pesquisa) já foi aplicado
            let recompute = recompute.clone();
            glib::idle_add_local_once(move || recompute());
        });
    }
    {
        let (recompute, state) = (recompute.clone(), std::cell::Cell::new((0, 0, 0)));
        w.add_tick_callback(move |w: &gtk::Widget, _| {
            let scroll = w.downcast_ref::<gtk::GridView>().and_then(|g| g.vadjustment())
                .or_else(|| w.downcast_ref::<gtk::ColumnView>().and_then(|g| g.vadjustment()))
                .map_or(0, |a| a.value() as i32);
            let now = (w.width(), w.height(), scroll);
            if now != state.get() {
                let first = state.get() == (0, 0, 0);
                state.set(now);
                if !first { recompute(); }
            }
            glib::ControlFlow::Continue
        });
    }
}

pub fn scrolled(w: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let sw = gtk::ScrolledWindow::builder().child(w).vexpand(true).build();
    // Grades quebram linha sozinhas: sem barra horizontal. Com a política automática o GridView recebia largura
    // "natural" de 200 colunas e criava (ligava) um widget para CADA item da pasta, sem virtualizar.
    if w.as_ref().is::<gtk::GridView>() { sw.set_hscrollbar_policy(gtk::PolicyType::Never); }
    keep_scroll_on_click(&sw, w.as_ref());
    sw
}

// Clicar num item parcialmente visível faz o GTK rolar a lista para "focar" o item, e tudo pula de lugar.
// Enquanto o clique é tratado (e um instante depois), qualquer rolagem automática é desfeita na hora, antes de
// ser desenhada. Barra de rolagem, roda do mouse e teclado continuam normais.
fn keep_scroll_on_click(sw: &gtk::ScrolledWindow, content: &gtk::Widget) {
    let g = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
    g.set_exclusive(false);
    let (swc, content) = (sw.downgrade(), content.downgrade());
    g.connect_pressed(move |_, _, x, y| {
        let (Some(sw), Some(content)) = (swc.upgrade(), content.upgrade()) else { return };
        // só cliques sobre os itens (não na barra de rolagem)
        let on_items = sw.pick(x, y, gtk::PickFlags::DEFAULT).map_or(false, |p| p.is_ancestor(&content) || p == content);
        if !on_items { return; }
        let adj = sw.vadjustment();
        let v = adj.value();
        let guard = Rc::new(std::cell::Cell::new(false));
        let id = {
            let g = guard.clone();
            adj.connect_value_changed(move |a| { if !g.get() && (a.value() - v).abs() > 0.01 { g.set(true); a.set_value(v); g.set(false); } })
        };
        let id = RefCell::new(Some(id));
        let adj2 = adj.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(350), move || { if let Some(i) = id.borrow_mut().take() { adj2.disconnect(i); } });
    });
    sw.add_controller(g);
}


// O GridView do GTK mantém realizados (ligados e com miniatura sendo gerada) até `max_columns * 30` itens
// (gtkgridview.c). Com max_columns = 200 eram 6000: todos os arquivos da pasta, visíveis ou não. Aqui o limite
// acompanha o número real de colunas (largura da área / largura da célula), recalculado quando muda.
pub fn limit_columns(grid: &gtk::GridView, zoom: &gtk::Adjustment, compact: bool) {
    grid.set_max_columns(4);
    let (zoom, last) = (zoom.clone(), std::cell::Cell::new((0, 0)));
    grid.add_tick_callback(move |g, _| {
        let (w, z) = (g.width(), zoom.value() as i32);
        if w > 0 && (w, z) != last.get() {
            last.set((w, z));
            let beside = TEXT_BESIDE.load(std::sync::atomic::Ordering::Relaxed);
            let custom = cell_size(if compact { 1 } else if beside { 3 } else { 0 }).0;
            let cell = if custom >= 64 { custom + 16 } else if compact { 108 } else if beside { z + 190 } else { z + 48 }; // largura mínima de uma célula (compacta: estimativa baixa)
            let cols = (w / cell.max(40)).max(1) as u32 + 1;
            if g.max_columns() != cols { g.set_max_columns(cols); }
        }
        glib::ControlFlow::Continue
    });
}

// ---------------------------------------------------------------- slider de matiz com faixa de cores

pub static HUE_RAINBOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn hsv_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let (c, hp) = (v * s, (h % 360.0) / 60.0);
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as i32 { 0 => (c, x, 0.0), 1 => (x, c, 0.0), 2 => (0.0, c, x), 3 => (0.0, x, c), 4 => (x, 0.0, c), _ => (c, 0.0, x) };
    let m = v - c;
    (((r + m) * 255.0) as u8, ((g + m) * 255.0) as u8, ((b + m) * 255.0) as u8)
}

// CSS da faixa: a rotação de 0 a 360° parte do azul das pastas, então o gradiente começa nele.
pub fn hue_css() -> String {
    let stops: Vec<String> = (0..=12).map(|i| {
        let (r, g, b) = hsv_rgb((215.0 + i as f32 * 30.0) % 360.0, 0.75, 0.95);
        format!("rgb({r},{g},{b}) {}%", i * 100 / 12)
    }).collect();
    format!("scale.gv-hue trough {{ background-image: linear-gradient(to right, {}); min-height: 10px; border-radius: 6px; border: 1px solid alpha(currentColor, 0.3); }}\nscale.gv-hue trough highlight {{ background: none; border: none; min-height: 0; min-width: 0; margin: 0; }}", stops.join(", "))
}

pub fn hue_scale(adj: &gtk::Adjustment) -> gtk::Scale {
    let s = gtk::Scale::new(gtk::Orientation::Horizontal, Some(adj));
    s.set_width_request(200);
    s.set_draw_value(true);
    sync_hue_class(&s);
    s
}

pub fn bright_scale(adj: &gtk::Adjustment) -> gtk::Scale {
    let s = gtk::Scale::new(gtk::Orientation::Horizontal, Some(adj));
    s.set_width_request(200);
    s.set_draw_value(true);
    s.add_css_class("gv-bright");
    s.add_mark(0.0, gtk::PositionType::Bottom, None);
    s
}

// Liga/desliga a faixa conforme a preferência (chamado sempre que o popover abre).
pub fn sync_hue_class(s: &gtk::Scale) {
    if HUE_RAINBOW.load(std::sync::atomic::Ordering::Relaxed) { s.add_css_class("gv-hue"); } else { s.remove_css_class("gv-hue"); }
}

fn collect_icons(w: &gtk::Widget, out: &mut Vec<FileIcon>) {
    if let Ok(i) = w.clone().downcast::<FileIcon>() { out.push(i); return; }
    let mut c = w.first_child();
    while let Some(ch) = c {
        collect_icons(&ch, out);
        c = ch.next_sibling();
    }
}

// Seleção ao vivo na caixa de arrasto. O GTK desenha a caixa, mas só aplica a seleção ao soltar o botão; aqui
// acompanhamos o mesmo arrasto (sem tomar o gesto dele) e marcamos/desmarcamos os itens visíveis que a caixa toca,
// à medida que ela cresce ou encolhe. Itens fora da tela (rolagem durante o arrasto) mantêm o estado que tinham.
pub fn live_rubberband(grid: &impl IsA<gtk::Widget>, sel: &gtk::MultiSelection, box_area: Option<&gtk::DrawingArea>) {
    let grid = grid.as_ref();
    struct Start { x: f64, y_content: f64, base: gtk::Bitset, own_box: bool }
    // caixa desenhada por nós quando o arrasto começa no branco à direita das colunas da lista:
    // a caixa do GTK mora dentro da área das colunas e fica invisível fora dela
    let rect: Rc<std::cell::Cell<Option<(f64, f64, f64, f64)>>> = Rc::default();
    if let Some(area) = box_area {
        let rect = rect.clone();
        area.set_draw_func(move |a, cr, _, _| {
            let Some((x, y, w, h)) = rect.get() else { return };
            let accent = { let c = a.color(); if c.alpha() < 0.05 { gdk::RGBA::new(0.21, 0.52, 0.89, 1.0) } else { c } };
            cr.set_source_rgba(accent.red() as f64, accent.green() as f64, accent.blue() as f64, 0.18);
            cr.rectangle(x, y, w, h);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(accent.red() as f64, accent.green() as f64, accent.blue() as f64, 0.9);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        });
    }
    let state: Rc<RefCell<Option<Start>>> = Rc::default();
    let vadj = {
        let g = grid.clone();
        move || g.downcast_ref::<gtk::GridView>().and_then(|v| v.vadjustment())
            .or_else(|| g.downcast_ref::<gtk::ColumnView>().and_then(|v| v.vadjustment()))
            .map_or(0.0, |a| a.value())
    };
    // O gesto de arrasto do próprio GTK "toma" o clique e cancelaria um GestureDrag nosso; por isso: clique (marca o
    // começo) + controlador de movimento, que não é cancelado.
    let click = gtk::GestureClick::builder().button(1).propagation_phase(gtk::PropagationPhase::Capture).build();
    {
        let (state, sel, weak, vadj) = (state.clone(), sel.clone(), grid.downgrade(), vadj.clone());
        let has_box = box_area.is_some();
        click.connect_pressed(move |g, _, x, y| {
            let Some(w) = weak.upgrade() else { return };
            let picked = w.pick(x, y, gtk::PickFlags::DEFAULT).map(|p| p.css_name().to_string());
            let empty = picked.as_deref().map_or(false, |c| matches!(c, "gridview" | "listview" | "columnview"));
            if !empty { *state.borrow_mut() = None; return; }
            let keep = g.current_event_state().intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK);
            let base = if keep { sel.selection() } else { gtk::Bitset::new_empty() };
            // na lista desenhamos a caixa nós mesmos: a do GTK mora dentro da área das colunas e some
            // quando o arrasto começa no branco à direita delas (o pick ali ainda é "listview")
            let own_box = has_box;
            *state.borrow_mut() = Some(Start { x, y_content: y + vadj(), base, own_box });
        });
    }
    {
        let (rect, area) = (rect.clone(), box_area.cloned());
        click.connect_released(move |_, _, _, _| {
            if rect.take().is_some() { if let Some(a) = &area { a.queue_draw(); } }
        });
    }
    grid.add_controller(click);

    let motion = gtk::EventControllerMotion::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    {
        let (state, sel, weak) = (state.clone(), sel.clone(), grid.downgrade());
        let (rect, area) = (rect.clone(), box_area.cloned());
        motion.connect_motion(move |m, bx, by| {
            let Some(w) = weak.upgrade() else { return };
            if !m.current_event_state().contains(gdk::ModifierType::BUTTON1_MASK) {
                *state.borrow_mut() = None;
                if rect.take().is_some() { if let Some(a) = &area { a.queue_draw(); } }
                return;
            }
            let st = state.borrow();
            let Some(st) = st.as_ref() else { return };
            // retângulo em coordenadas da view: canto fixo (acompanha a rolagem) e canto sob o mouse
            let (ax, ay) = (st.x, st.y_content - vadj());
            let (l, r, tp, bt) = (ax.min(bx), ax.max(bx), ay.min(by), ay.max(by));
            if st.own_box {
                rect.set(Some((l, tp, r - l, bt - tp)));
                if let Some(a) = &area { a.queue_draw(); }
            }
            let selected = st.base.copy();
            let mask = gtk::Bitset::new_empty();
            // itens visíveis com o retângulo que a caixa precisa tocar: na grade é a célula; na lista
            // é a linha inteira (a caixa da coluna Nome é só o começo dela)
            let mut cells: Vec<(u32, f64, f64, f64, f64)> = Vec::new();
            if w.is::<gtk::ColumnView>() {
                let mut icons = Vec::new();
                collect_icons(&w, &mut icons);
                for icon in icons {
                    let Some(cell) = icon.parent() else { continue };
                    let Some(rc) = cell.compute_bounds(&w) else { continue };
                    cells.push((icon.pos(), 0.0, rc.y() as f64, w.width() as f64, rc.height() as f64));
                }
            } else {
                let mut c = w.first_child();
                while let Some(ch) = c {
                    c = ch.next_sibling();
                    // a célula é ShapedBin → Overlay (rótulo do grupo) → caixa → FileIcon; o filho direto não é o ícone
                    let Some(icon) = crate::icon::find_icon(&ch) else { continue };
                    let Some(rc) = ch.compute_bounds(&w) else { continue };
                    cells.push((icon.pos(), rc.x() as f64, rc.y() as f64, rc.width() as f64, rc.height() as f64));
                }
            }
            for (pos, cx, cy, cw, chh) in cells {
                if pos == gtk::INVALID_LIST_POSITION { continue; }
                mask.add(pos);
                if cx < r && cx + cw > l && cy < bt && cy + chh > tp { selected.add(pos); }
            }
            sel.set_selection(&selected, &mask);
        });
    }
    grid.add_controller(motion);
}

// Ordenar por / Agrupar por, nos moldes do Dolphin (KFileItemModel): a ordenação vale por "papel" (nome, tamanho,
// datas, tipo…) e o agrupamento separa os itens por categorias visuais (cabeçalhos).
// Papéis que dependem do indexador (avaliação, tags, comentário, metadados de documento/imagem/áudio/vídeo) não existem aqui.
use crate::{ctxmenu::Entry, i18n::tr};
use gtk::{gio, glib, prelude::*};
use std::{cell::{Cell, RefCell}, cmp::Ordering, path::PathBuf, rc::Rc};

pub struct Role { pub id: &'static str, pub key: &'static str, pub other: bool }

pub const ROLES: &[Role] = &[
    Role { id: "text", key: "sort_name", other: false },
    Role { id: "size", key: "sort_size", other: false },
    Role { id: "modificationtime", key: "sort_modified", other: false },
    Role { id: "creationtime", key: "sort_created", other: false },
    Role { id: "accesstime", key: "sort_accessed", other: false },
    Role { id: "type", key: "sort_type", other: false },
    Role { id: "path", key: "sort_path", other: true },
    Role { id: "folder", key: "sort_folder", other: true },
    Role { id: "extension", key: "sort_extension", other: true },
    Role { id: "destination", key: "sort_destination", other: true },
    Role { id: "permissions", key: "sort_permissions", other: true },
    Role { id: "owner", key: "sort_owner", other: true },
    Role { id: "group", key: "sort_group", other: true },
];

#[derive(Clone, PartialEq, Debug)]
pub enum Group { None, SameAsSort, Role(String) }

#[derive(Clone, Debug)]
pub struct Spec { pub role: String, pub desc: bool, pub group: Group }

impl Default for Spec { fn default() -> Self { Spec { role: "text".into(), desc: false, group: Group::None } } }

impl Spec {
    // Papel usado no agrupamento (None = sem grupos).
    pub fn group_role(&self) -> Option<String> {
        match &self.group { Group::None => None, Group::SameAsSort => Some(self.role.clone()), Group::Role(r) => Some(r.clone()) }
    }
    // Formas compactas guardadas em folders.toml: grupo "" = nenhum, "same" = igual à ordenação, ou o id do papel.
    pub fn group_key(&self) -> String {
        match &self.group { Group::None => String::new(), Group::SameAsSort => "same".into(), Group::Role(r) => r.clone() }
    }
    pub fn group_from_key(k: &str) -> Group {
        match k { "" => Group::None, "same" => Group::SameAsSort, r if ROLES.iter().any(|x| x.id == r) => Group::Role(r.to_string()), _ => Group::None }
    }
}

// ---------------------------------------------------------------- chaves de ordenação

fn info_path(i: &gio::FileInfo) -> Option<PathBuf> {
    i.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path())
}

fn is_dir(i: &gio::FileInfo) -> bool { i.file_type() == gio::FileType::Directory }

fn ext_of(i: &gio::FileInfo) -> String {
    if is_dir(i) { return String::new(); }
    std::path::Path::new(i.display_name().as_str()).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

// Para ordenar por tamanho: arquivos pelo tamanho; pastas pelo número de itens (já calculado, senão 0).
fn size_key(i: &gio::FileInfo) -> i64 {
    if is_dir(i) { i.attribute_string("custom::count").and_then(|s| s.parse().ok()).unwrap_or(0) } else { i.size() }
}

fn time_of(i: &gio::FileInfo, role: &str) -> i64 {
    match role {
        "creationtime" => i.attribute_uint64("time::created") as i64,
        "accesstime" => i.attribute_uint64("time::access") as i64,
        _ => i.modification_date_time().map_or(0, |d| d.to_unix()),
    }
}

// Valor de texto dos papéis "de texto" (tipo, extensão, caminho, pasta, destino do link, dono, grupo).
fn text_value(i: &gio::FileInfo, role: &str) -> String {
    match role {
        "type" => i.content_type().map(|c| gio::content_type_get_description(&c).to_string()).unwrap_or_default(),
        "extension" => ext_of(i),
        "path" => info_path(i).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        "folder" => info_path(i).and_then(|p| p.parent().and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))).unwrap_or_default(),
        // has_attribute antes: sem o atributo (arquivo comum) symlink_target() gera GLib-GIO-CRITICAL
        "destination" => if i.has_attribute("standard::symlink-target") { i.symlink_target().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default() } else { String::new() },
        "owner" => i.attribute_string("owner::user").map(|s| s.to_string()).unwrap_or_default(),
        "group" => i.attribute_string("owner::group").map(|s| s.to_string()).unwrap_or_default(),
        _ => i.display_name().to_string(),
    }
}

fn mode_of(i: &gio::FileInfo) -> u32 { i.attribute_uint32("unix::mode") & 0o777 }

// Colação natural no estilo do Dolphin (QCollator numérico + locale): números pelo valor ("2" antes de "10")
// e acentos junto da letra base ("Árvore" com os A, não depois de "zeta"). O nível primário ignora acento e
// maiúsculas; o secundário distingue o acento; o desempate final é o texto original.
pub fn cmp_name(a: &str, b: &str) -> Ordering {
    cmp_name_level(a, b, true).then_with(|| cmp_name_level(a, b, false)).then_with(|| a.cmp(b))
}

fn fold_ch(c: char, primary: bool) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    if !primary { return c; }
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ì'..='ï' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĺ' | 'ļ' | 'ľ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' | 'ß' => 's',
        'ţ' | 'ť' | 'þ' => 't',
        'ù'..='ü' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'æ' => 'a',
        'œ' => 'o',
        _ => c,
    }
}

fn take_num(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Vec<char> {
    while it.peek() == Some(&'0') { it.next(); }
    let mut digits = Vec::new();
    while it.peek().copied().is_some_and(|c| c.is_ascii_digit()) { digits.push(it.next().unwrap()); }
    digits
}

fn cmp_name_level(a: &str, b: &str, primary: bool) -> Ordering {
    let (mut ia, mut ib) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (ia.peek().copied(), ib.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let (da, db) = (take_num(&mut ia), take_num(&mut ib));
                let o = da.len().cmp(&db.len()).then_with(|| da.cmp(&db));
                if o != Ordering::Equal { return o; }
            }
            (Some(ca), Some(cb)) => match fold_ch(ca, primary).cmp(&fold_ch(cb, primary)) {
                Ordering::Equal => { ia.next(); ib.next(); }
                o => return o,
            },
        }
    }
}

fn cmp_role(role: &str, a: &gio::FileInfo, b: &gio::FileInfo) -> Ordering {
    match role {
        "size" => size_key(a).cmp(&size_key(b)),
        "modificationtime" | "creationtime" | "accesstime" => time_of(a, role).cmp(&time_of(b, role)),
        "permissions" => mode_of(a).cmp(&mode_of(b)),
        "text" => cmp_name(&a.display_name(), &b.display_name()),
        r => text_value(a, r).to_lowercase().cmp(&text_value(b, r).to_lowercase()),
    }
}

// ---------------------------------------------------------------- agrupamento

#[derive(PartialEq, PartialOrd)]
enum GOrd { I(i64), S(String) }

// Dias desde 1970 de uma data civil (algoritmo de Howard Hinnant).
fn days_from_civil(y: i32, m: i32, d: i32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn day_of(dt: &glib::DateTime) -> i64 { days_from_civil(dt.year(), dt.month(), dt.day_of_month()) }

fn fmt(dt: &glib::DateTime, f: &str) -> String { dt.format(f).map(|s| s.to_string()).unwrap_or_default() }

// (ordem, rótulo) do grupo de data, como o Dolphin: Hoje, Ontem, dias da semana, semanas atrás, mês/ano…
// A ordem é a âncora (dia mais recente) do intervalo do grupo, então cresce com o tempo.
fn time_group(secs: i64) -> (i64, String) {
    let (Ok(file), Ok(now)) = (glib::DateTime::from_unix_local(secs), glib::DateTime::now_local()) else { return (0, String::new()) };
    let today = day_of(&now);
    let dist = (today - day_of(&file)).max(0);
    let same_month = file.year() == now.year() && file.month() == now.month();
    if same_month {
        return match dist / 7 {
            0 => match dist {
                0 => (today, tr("grp_today")),
                1 => (today - 1, tr("grp_yesterday")),
                _ => (today - dist, fmt(&file, "%A")),
            },
            1 => (today - 7, tr("grp_week1")),
            2 => (today - 14, tr("grp_week2")),
            3 => (today - 21, tr("grp_week3")),
            _ => (today - 28, tr("grp_earlier_month")),
        };
    }
    let (ly, lm) = if now.month() == 1 { (now.year() - 1, 12) } else { (now.year(), now.month() - 1) };
    if file.year() == ly && file.month() == lm {
        let my = fmt(&file, "%B, %Y");
        return if dist == 1 { (today - 1, format!("{} ({my})", tr("grp_yesterday"))) }
            else if dist <= 7 { (today - dist, format!("{} ({my})", fmt(&file, "%A"))) }
            else if dist <= 14 { (today - 8, format!("{} ({my})", tr("grp_week1"))) }
            else if dist <= 21 { (today - 15, format!("{} ({my})", tr("grp_week2"))) }
            else if dist <= 28 { (today - 22, format!("{} ({my})", tr("grp_week3"))) }
            else { (days_from_civil(ly, lm, 1), format!("{} {my}", tr("grp_earlier_on"))) };
    }
    (days_from_civil(file.year(), file.month(), 1), fmt(&file, "%B, %Y"))
}

// Letra latina sem acento (Á → A); None para outros alfabetos.
fn base_letter(c: char) -> Option<char> {
    Some(match c {
        'A'..='Z' => c,
        'À'..='Å' => 'A', 'Ç' => 'C', 'È'..='Ë' => 'E', 'Ì'..='Ï' => 'I', 'Ñ' => 'N',
        'Ò'..='Ö' | 'Ø' => 'O', 'Ù'..='Ü' => 'U', 'Ý' => 'Y',
        _ => return None,
    })
}

fn name_group(name: &str) -> (i64, String) {
    let mut ch = name.chars();
    let mut c = ch.next().unwrap_or(' ');
    if c == '~' { if let Some(n) = ch.next() { c = n; } }
    let up: char = c.to_uppercase().next().unwrap_or(c);
    if up.is_alphabetic() {
        // letras latinas acentuadas entram no grupo da letra base (Á → A); outros alfabetos, na própria letra
        if let Some(l) = base_letter(up) { return (100 + (l as i64 - 'A' as i64), l.to_string()); }
        return (1000 + up as i64, up.to_string());
    }
    if up.is_ascii_digit() { (1, "0 - 9".into()) } else { (0, tr("grp_others")) }
}

fn perm_text(bits: u32) -> String {
    let mut v = vec![];
    if bits & 4 != 0 { v.push(tr("perm_read")); }
    if bits & 2 != 0 { v.push(tr("perm_write")); }
    if bits & 1 != 0 { v.push(tr("perm_exec")); }
    if v.is_empty() { tr("perm_none") } else { v.join(", ") }
}

// Grupos de tamanho do Dolphin: Pastas, Pequeno (< 5 MB), Médio (< 10 MB), Grande.
fn size_group(i: &gio::FileInfo) -> (i64, String) {
    if is_dir(i) { return (0, tr("grp_folders")); }
    let s = i.size();
    if s < 5 * 1024 * 1024 { (1, tr("grp_small")) } else if s < 10 * 1024 * 1024 { (2, tr("grp_medium")) } else { (3, tr("grp_big")) }
}

fn group_of(role: &str, i: &gio::FileInfo) -> (GOrd, String) {
    match role {
        "text" => { let (o, l) = name_group(&i.display_name()); (GOrd::I(o), l) }
        "size" => { let (o, l) = size_group(i); (GOrd::I(o), l) }
        "modificationtime" | "creationtime" | "accesstime" => { let (o, l) = time_group(time_of(i, role)); (GOrd::I(o), l) }
        "permissions" => {
            let m = mode_of(i);
            (GOrd::I(m as i64), tr("grp_perm").replace("{u}", &perm_text(m >> 6 & 7)).replace("{g}", &perm_text(m >> 3 & 7)).replace("{o}", &perm_text(m & 7)))
        }
        r => { let v = text_value(i, r); (GOrd::S(v.to_lowercase()), if v.is_empty() { tr("grp_none") } else { v }) }
    }
}

// Rótulo do grupo do item (cabeçalho). `role` = papel de agrupamento.
pub fn group_label(role: &str, i: &gio::FileInfo) -> String { group_of(role, i).1 }

// ---------------------------------------------------------------- controle por aba

pub struct SortCtl {
    pub spec: Rc<RefCell<Spec>>,
    pub folders_first: Rc<Cell<bool>>,
    pub hidden_last: Rc<Cell<bool>>,
    role_sorter: gtk::CustomSorter,
    group_sorter: gtk::CustomSorter,
    folders_sorter: gtk::CustomSorter,
    hidden_sorter: gtk::CustomSorter,
    model: RefCell<Option<gtk::SortListModel>>,
    list: RefCell<Option<(gtk::ColumnView, Vec<(gtk::ColumnViewColumn, &'static str)>)>>,
    grids: RefCell<Option<(Vec<gtk::GridView>, gtk::MultiSelection)>>,
    last_group: RefCell<Option<String>>,
    syncing: Cell<bool>,
    pub on_user_change: RefCell<Option<Rc<dyn Fn()>>>,
}

impl SortCtl {
    pub fn new(folders_first: bool, hidden_last: bool) -> Rc<SortCtl> {
        let spec = Rc::new(RefCell::new(Spec::default()));
        let (ff, hl) = (Rc::new(Cell::new(folders_first)), Rc::new(Cell::new(hidden_last)));
        let s = spec.clone();
        let role_sorter = gtk::CustomSorter::new(move |a, b| {
            let (Some(a), Some(b)) = (a.downcast_ref::<gio::FileInfo>(), b.downcast_ref::<gio::FileInfo>()) else { return gtk::Ordering::Equal };
            let sp = s.borrow();
            let o = cmp_role(&sp.role, a, b);
            (if sp.desc { o.reverse() } else { o }).into()
        });
        let s = spec.clone();
        let group_sorter = gtk::CustomSorter::new(move |a, b| {
            let (Some(a), Some(b)) = (a.downcast_ref::<gio::FileInfo>(), b.downcast_ref::<gio::FileInfo>()) else { return gtk::Ordering::Equal };
            let sp = s.borrow();
            let Some(role) = sp.group_role() else { return gtk::Ordering::Equal };
            let o = group_of(&role, a).0.partial_cmp(&group_of(&role, b).0).unwrap_or(Ordering::Equal);
            (if sp.desc { o.reverse() } else { o }).into()
        });
        let f = ff.clone();
        let folders_sorter = gtk::CustomSorter::new(move |a, b| {
            if !f.get() { return gtk::Ordering::Equal; }
            let d = |o: &glib::Object| o.downcast_ref::<gio::FileInfo>().map_or(false, is_dir);
            d(b).cmp(&d(a)).into() // pasta (true) vem antes
        });
        let h = hl.clone();
        let hidden_sorter = crate::view::hidden_last_sorter(h);
        Rc::new(SortCtl {
            spec, folders_first: ff, hidden_last: hl, role_sorter, group_sorter, folders_sorter, hidden_sorter,
            model: RefCell::new(None), list: RefCell::new(None), grids: RefCell::new(None), last_group: RefCell::new(None), syncing: Cell::new(false), on_user_change: RefCell::new(None),
        })
    }

    // Fixados > pastas primeiro > ocultos por último > grupo > papel escolhido > nome (desempate).
    pub fn multi(&self) -> gtk::MultiSorter {
        let m = gtk::MultiSorter::new();
        m.append(crate::pins::sorter());
        m.append(self.folders_sorter.clone());
        m.append(self.hidden_sorter.clone());
        m.append(self.group_sorter.clone());
        m.append(self.role_sorter.clone());
        m.append(crate::view::name_sorter());
        m
    }

    // As grades (ícones e compacto) precisam ser religadas ao mudar o agrupamento para atualizar o rótulo dos grupos.
    pub fn bind_grids(&self, grids: Vec<gtk::GridView>, sel: &gtk::MultiSelection) { *self.grids.borrow_mut() = Some((grids, sel.clone())); }

    pub fn attach(&self, model: &gtk::SortListModel) { *self.model.borrow_mut() = Some(model.clone()); }

    // Liga os cabeçalhos clicáveis da lista (Nome/Tamanho/Modificado) à ordenação.
    pub fn bind_list(self: &Rc<Self>, list: &gtk::ColumnView, cols: Vec<(gtk::ColumnViewColumn, &'static str)>) {
        *self.list.borrow_mut() = Some((list.clone(), cols.clone()));
        if let Some(cs) = list.sorter() {
            let this = Rc::downgrade(self);
            cs.connect_changed(move |s, _| {
                let Some(this) = this.upgrade() else { return };
                if this.syncing.get() { return; }
                let Some(cvs) = s.downcast_ref::<gtk::ColumnViewSorter>() else { return };
                let Some(col) = cvs.primary_sort_column() else { return };
                let Some(role) = cols.iter().find(|(c, _)| *c == col).map(|(_, r)| *r) else { return };
                {
                    let mut sp = this.spec.borrow_mut();
                    sp.role = role.to_string();
                    sp.desc = cvs.primary_sort_order() == gtk::SortType::Descending;
                }
                this.apply();
                let f = this.on_user_change.borrow().clone();
                if let Some(f) = f { f(); }
            });
        }
    }

    // Reaplica a especificação: reordena, liga/desliga as seções e acerta a seta do cabeçalho da lista.
    pub fn apply(&self) {
        self.folders_sorter.changed(gtk::SorterChange::Different);
        self.hidden_sorter.changed(gtk::SorterChange::Different);
        self.role_sorter.changed(gtk::SorterChange::Different);
        self.group_sorter.changed(gtk::SorterChange::Different);
        let grouped = self.spec.borrow().group_role().is_some();
        if let Some(m) = self.model.borrow().as_ref() {
            m.set_section_sorter(if grouped { Some(&self.group_sorter) } else { None::<&gtk::CustomSorter> });
        }
        let now = self.spec.borrow().group_role();
        let refresh = now.is_some() || *self.last_group.borrow() != now;
        *self.last_group.borrow_mut() = now;
        if refresh {
            if let Some((grids, sel)) = self.grids.borrow().clone() {
                glib::idle_add_local_once(move || { for g in &grids { g.set_model(None::<&gtk::MultiSelection>); g.set_model(Some(&sel)); } });
            }
        }
        if let Some((list, cols)) = self.list.borrow().as_ref() {
            let (role, desc) = { let s = self.spec.borrow(); (s.role.clone(), s.desc) };
            self.syncing.set(true);
            let col = cols.iter().find(|(_, r)| *r == role).map(|(c, _)| c);
            list.sort_by_column(None::<&gtk::ColumnViewColumn>, gtk::SortType::Ascending); // limpa a ordem anterior (senão fica como secundária)
            list.sort_by_column(col, if desc { gtk::SortType::Descending } else { gtk::SortType::Ascending });
            self.syncing.set(false);
        }
    }

    pub fn set_spec(&self, spec: Spec) { *self.spec.borrow_mut() = spec; self.apply(); }

    fn user_changed(&self) { self.apply(); let f = self.on_user_change.borrow().clone(); if let Some(f) = f { f(); } }

    pub fn set_role(&self, role: &str) { self.spec.borrow_mut().role = role.to_string(); self.user_changed(); }
    pub fn set_desc(&self, desc: bool) { self.spec.borrow_mut().desc = desc; self.user_changed(); }
    pub fn set_group(&self, g: Group) { self.spec.borrow_mut().group = g; self.user_changed(); }
    pub fn set_folders_first(&self, on: bool) { self.folders_first.set(on); self.user_changed(); }
    pub fn set_hidden_last(&self, on: bool) { self.hidden_last.set(on); self.user_changed(); }

    // Cabeçalhos de grupo da lista (ColumnView): o texto vem do primeiro item da seção.
    pub fn header_factory(self: &Rc<Self>) -> gtk::SignalListItemFactory {
        let f = gtk::SignalListItemFactory::new();
        let this = Rc::downgrade(self);
        f.connect_bind(move |_, h| {
            let h = h.downcast_ref::<gtk::ListHeader>().unwrap();
            let Some(this) = this.upgrade() else { return };
            // sem agrupamento o ColumnView ainda cria uma seção única: o cabeçalho dela fica sem conteúdo (altura zero)
            let role = this.spec.borrow().group_role();
            match (role, h.item().and_downcast::<gio::FileInfo>()) {
                (Some(r), Some(i)) => {
                    let l = gtk::Label::builder().xalign(0.0).margin_start(10).margin_top(10).margin_bottom(4).label(group_label(&r, &i)).build();
                    l.add_css_class("heading");
                    h.set_child(Some(&l));
                }
                _ => h.set_child(None::<&gtk::Widget>),
            }
        });
        f
    }

    pub fn grouping_role(&self) -> Option<String> { self.spec.borrow().group_role() }
}

// ---------------------------------------------------------------- menus (Exibir e área vazia)

thread_local! { static CURRENT: RefCell<Option<Rc<SortCtl>>> = const { RefCell::new(None) }; }

pub fn set_current(c: &Rc<SortCtl>) { CURRENT.with(|x| *x.borrow_mut() = Some(c.clone())); }

pub fn current() -> Option<Rc<SortCtl>> { CURRENT.with(|x| x.borrow().clone()) }

fn order_labels(role: &str) -> (String, String) {
    let k = match role {
        "text" | "type" | "extension" | "path" | "folder" | "destination" | "owner" | "group" => "az",
        "size" => "size",
        "modificationtime" | "creationtime" | "accesstime" => "time",
        _ => "plain",
    };
    (tr(&format!("sort_asc_{k}")), tr(&format!("sort_desc_{k}")))
}

fn role_entries(action: &str, sel: Option<&str>) -> Vec<Entry> {
    let mk = |r: &Role| Entry::new(tr(r.key), None, action).with_target(r.id.to_variant()).checked(sel == Some(r.id));
    let mut items: Vec<Entry> = ROLES.iter().filter(|r| !r.other).map(mk).collect();
    items.push(Entry::submenu(tr("sort_other"), None, ROLES.iter().filter(|r| r.other).map(mk).collect()));
    items
}

// "Ordenar por": papéis, ascendente/descendente (com textos que mudam conforme o papel), pastas primeiro, ocultos por último.
pub fn sort_menu(icon: Option<gio::Icon>) -> Entry {
    let (spec, ff, hl) = current().map_or((Spec::default(), true, false), |c| (c.spec.borrow().clone(), c.folders_first.get(), c.hidden_last.get()));
    let mut items = role_entries("win.sort-role", Some(&spec.role));
    let (asc, desc) = order_labels(&spec.role);
    items.push(Entry::new(asc, None, "win.sort-order").with_target("asc".to_variant()).checked(!spec.desc));
    items.push(Entry::new(desc, None, "win.sort-order").with_target("desc".to_variant()).checked(spec.desc));
    items.push(Entry::new(tr("sort_folders_first"), None, "win.sort-folders-first").checked(ff));
    items.push(Entry::new(tr("sort_hidden_last"), None, "win.sort-hidden-last").checked(hl));
    Entry::submenu(tr("sort_by"), icon, items)
}

// "Agrupar por": Nenhum, Igual à ordenação e os mesmos papéis.
pub fn group_menu(icon: Option<gio::Icon>) -> Entry {
    let g = current().map_or(Group::None, |c| c.spec.borrow().group.clone());
    let mut items = vec![
        Entry::new(tr("group_none"), None, "win.group-by").with_target("".to_variant()).checked(g == Group::None),
        Entry::new(tr("group_same"), None, "win.group-by").with_target("same".to_variant()).checked(g == Group::SameAsSort),
    ];
    let sel = if let Group::Role(r) = &g { Some(r.as_str()) } else { None };
    items.extend(role_entries("win.group-by", sel));
    Entry::submenu(tr("group_by"), icon, items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_days() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11017);
        assert_eq!(days_from_civil(2026, 12, 14) - days_from_civil(2026, 12, 13), 1);
    }

    #[test]
    fn name_groups() {
        assert_eq!(name_group("alfa").1, "A");
        assert_eq!(name_group("Árvore").1, "A");
        assert_eq!(name_group("~backup").1, "B");
        assert_eq!(name_group("1dois").1, "0 - 9");
        assert_eq!(name_group("_x").0, 0);
        assert!(name_group("1a").0 < name_group("a").0);
    }

    #[test]
    fn natural_names() {
        assert_eq!(cmp_name("Árvore", "zeta"), Ordering::Less);
        assert_eq!(cmp_name("árvore", "asa"), Ordering::Less);
        assert_eq!(cmp_name("arvore", "Árvore"), Ordering::Less);
        assert_eq!(cmp_name("file2", "file10"), Ordering::Less);
        assert_eq!(cmp_name("file2", "file2"), Ordering::Equal);
        assert_eq!(cmp_name("img2b", "img10a"), Ordering::Less);
        assert_eq!(cmp_name("Banana", "árvore"), Ordering::Greater);
    }

    #[test]
    fn group_roundtrip() {
        for g in [Group::None, Group::SameAsSort, Group::Role("size".into())] {
            let s = Spec { role: "text".into(), desc: false, group: g.clone() };
            assert_eq!(Spec::group_from_key(&s.group_key()), g);
        }
        assert_eq!(Spec::group_from_key("inexistente"), Group::None);
    }
}

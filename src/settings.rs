// Preferências da Gaveta em TOML: ~/.config/gaveta/config.toml
use gtk::glib;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn default_archive_tool() -> String { "gaveta".into() }
fn default_archive_format() -> String { "7z".into() }
fn default_archive_level() -> u32 { 5 }

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub window_width: i32,
    pub window_height: i32,
    pub maximized: bool,
    pub list_view: bool,
    pub view_mode: String,
    pub show_hidden: bool,
    pub hidden_last: bool,
    pub zoom: f64,
    pub zoom_icons: f64,   // tamanho padrão (unidade do slider) por tipo de visualização
    pub zoom_compact: f64,
    pub zoom_list: f64,
    pub show_sidebar: bool,
    pub sidebar_tree: bool, // lateral em modo árvore
    pub show_preview: bool,
    pub show_menubar: bool,
    pub notification_sounds: bool, // som de aviso em confirmações perigosas e erros
    pub show_statusbar: bool, // texto de status (itens, seleção) no rodapé
    pub shortcuts: std::collections::HashMap<String, Vec<String>>, // atalhos alterados: "win.copy" -> ["<Control>c"] (vazio = sem atalho)
    pub start_in_last_folder: bool,
    pub last_folder: String,
    pub start_in_selected_folder: bool, // abrir na pasta escolhida em `start_folder`
    pub start_folder: String,
    pub bottom_height: i32, // 0 = automática
    pub symbolic_sidebar: bool, // padrão: ícones coloridos
    pub symbolic_buttons: bool,
    pub disabled_menu: Vec<String>, // ids de itens do menu de contexto desativados (no Gaveta)
    pub gaveta_disabled_nemo: Vec<String>, // ações do Nemo desativadas apenas dentro do Gaveta (sem alterar o Nemo)
    pub context_icons: String,      // "color" | "symbolic" | "off"
    pub nemo_compat: bool,          // usar/ler ações do Nemo/Cinnamon sem alterar o próprio Nemo ao desativar no Gaveta
    pub bulk_command: String, // ferramenta externa de renomeação em lote
    pub remember_folder_views: bool, // lembrar modo de exibição e zoom de cada pasta
    pub gtk_theme: String, // vazio = padrão do sistema
    pub language: String, // vazio = idioma do sistema; senão o código ("pt-BR", "en", …)
    #[serde(default = "default_archive_tool")]
    pub archive_tool: String, // "gaveta" | id de ferramenta | "custom"
    #[serde(default = "default_archive_format")]
    pub archive_format: String, // "7z", "zip", "tar", "tar.gz", "tar.xz", "tar.bz2"
    #[serde(default = "default_archive_level")]
    pub archive_level: u32, // 0, 1, 5 ou 9
    pub archive_custom_add: String,
    pub archive_custom_extract: String,
    pub archive_custom_extract_to: String,
    pub mosaic_per_theme: bool,
    pub toolbar_left: Vec<String>,  // ordem dos botões do lado esquerdo (vazio = padrão)
    pub toolbar_right: Vec<String>, // ordem dos botões do lado direito (vazio = padrão)
    pub hue_rainbow: bool, // faixa de cores no slider de matiz
    pub corner_mode: String, // "css" (o que o tema desenha), "theme" (estilo gravado no tema) ou "custom"
    pub corner_areas: std::collections::HashMap<String, String>, // área -> id do preset (modo custom)
    pub corner_blends: std::collections::HashMap<String, String>, // área -> modo de mesclagem das peças do canto
    pub text_font: String,  // "" = fonte do sistema
    pub text_style: String, // "" = padrão da fonte (Regular, Bold…)
    pub text_size: f32,     // pt; 0 = padrão do sistema
    pub text_lines: u32,    // máximo de linhas dos nomes na grade; 0 = ilimitado
    pub size_side: f32,     // pt por área; 0 = segue o tamanho acima
    pub size_menu: f32,
    pub size_icons: f32,
    pub category_remove_action: String, // ao remover uma categoria da lateral: "ask" | "delete" (com os marcadores) | "move" (marcadores sobem)
    pub panel_disabled: Vec<String>, // itens desligados no menu do ícone no painel ("home", "trash", "fav:<caminho>", "cust:<caminho>")
    pub panel_shortcuts: Vec<PanelShortcut>, // atalhos personalizados do menu do ícone no painel
    pub plugins_enabled: Vec<String>, // ids dos plugins ativados (Preferências ▸ Plugins)
    pub mosaic: Mosaic, // por último: o TOML exige tabelas depois dos valores simples

    #[serde(default = "default_folders_first")]
    pub folders_first: bool,
    #[serde(default = "default_confirm_delete")]
    pub confirm_delete: bool,
    #[serde(default = "default_single_click_open")]
    pub single_click_open: bool,
    #[serde(default = "default_show_col_size")]
    pub show_col_size: bool,
    #[serde(default = "default_show_col_modified")]
    pub show_col_modified: bool,
    #[serde(default = "default_show_col_type")]
    pub show_col_type: bool,
    #[serde(default = "default_show_col_perms")]
    pub show_col_perms: bool,
    #[serde(default = "default_show_thumbnails")]
    pub show_thumbnails: bool,
    #[serde(default = "default_max_thumb_mb")]
    pub max_thumb_mb: u32,
    #[serde(default = "default_count_folder_items")]
    pub count_folder_items: bool,
    #[serde(default = "default_ctx_open_tab")]
    pub ctx_open_tab: bool,
    #[serde(default = "default_ctx_copy_move")]
    pub ctx_copy_move: bool,
    #[serde(default = "default_ctx_terminal")]
    pub ctx_terminal: bool,
    #[serde(default = "default_ctx_properties")]
    pub ctx_properties: bool,
    #[serde(default = "default_toolbar_hidden")]
    pub toolbar_hidden: Vec<String>,

    // Preferências gerais estilo Nemo (1.1.0)
    #[serde(default)]
    pub double_click_blank_home: bool, // clique duplo no branco vai à pasta principal
    #[serde(default)]
    pub open_folder_new_window: bool, // abrir cada pasta em sua própria janela
    #[serde(default)]
    pub rename_on_double_click_name: bool, // clique duplo no nome renomeia
    #[serde(default)]
    pub disable_file_queue: bool, // operações de arquivo em paralelo, sem fila
    #[serde(default)]
    pub always_dual_pane: bool, // iniciar sempre em painel duplo
    #[serde(default)]
    pub restore_tabs: bool, // restaurar as abas da última janela ao iniciar
    #[serde(default = "default_true")]
    pub expand_rows_on_drag: bool, // expandir linhas da árvore ao arrastar sobre elas
    #[serde(default = "default_exec_text_action")]
    pub exec_text_action: String, // "run" | "view" | "ask"
    #[serde(default)]
    pub confirm_trash: bool, // perguntar antes de mover para a lixeira
    #[serde(default = "default_true")]
    pub show_delete_command: bool, // comando excluir que não usa a lixeira nos menus
    #[serde(default)]
    pub delete_key_bypasses_trash: bool, // Delete exclui de vez em vez de ir à lixeira
    #[serde(default = "default_true")]
    pub media_automount: bool,
    #[serde(default = "default_true")]
    pub media_auto_open: bool,
    #[serde(default = "default_true")]
    pub media_autorun_ask: bool,
    #[serde(default)]
    pub media_close_on_unmount: bool,
    #[serde(default = "default_true")]
    pub media_detect_content: bool,
    #[serde(default)]
    pub text_beside_icons: bool, // Exibir: nome ao lado do ícone na grade
    #[serde(default)]
    pub session_tabs: Vec<Vec<String>>, // abas (grupos) e painéis da última janela, p/ restaurar
    #[serde(default)]
    pub session_active: usize,
    // Tamanho das células por modo de visualização (0 = automático, seguindo zoom/tema)
    #[serde(default)] pub cell_w_icons: i32,
    #[serde(default)] pub cell_h_icons: i32,
    #[serde(default)] pub cell_w_compact: i32,
    #[serde(default)] pub cell_h_compact: i32,
    #[serde(default)] pub cell_w_list: i32, // largura da coluna Nome
    #[serde(default)] pub cell_h_list: i32, // altura da linha
    #[serde(default = "default_true")] pub own_titlebar_wayland: bool, // barra de título própria onde o compositor não decora (Cinnamon Wayland)
    #[serde(default)] pub copy_name_pattern: String, // vazio = padrão localizado " (cópia #)"; texto do usuário vale em qualquer idioma
    #[serde(default)] pub cell_w_beside: i32,
    #[serde(default)] pub cell_h_beside: i32,

}

impl Default for Settings {
    fn default() -> Self {
        Self {
            window_width: 1100, window_height: 680, maximized: false, list_view: false, view_mode: "grid".into(), show_hidden: false, hidden_last: true, zoom: 96.0, zoom_icons: 96.0, zoom_compact: 96.0, zoom_list: 96.0,
            show_sidebar: true, sidebar_tree: false, show_preview: false, show_menubar: true, show_statusbar: true, notification_sounds: true, shortcuts: Default::default(),
            folders_first: default_folders_first(),
            confirm_delete: default_confirm_delete(),
            single_click_open: default_single_click_open(),
            show_col_size: default_show_col_size(),
            show_col_modified: default_show_col_modified(),
            show_col_type: default_show_col_type(),
            show_col_perms: default_show_col_perms(),
            show_thumbnails: default_show_thumbnails(),
            max_thumb_mb: default_max_thumb_mb(),
            count_folder_items: default_count_folder_items(),
            ctx_open_tab: default_ctx_open_tab(),
            ctx_copy_move: default_ctx_copy_move(),
            ctx_terminal: default_ctx_terminal(),
            ctx_properties: default_ctx_properties(),
            toolbar_hidden: default_toolbar_hidden(),
            double_click_blank_home: false, open_folder_new_window: false, rename_on_double_click_name: false,
            disable_file_queue: false, always_dual_pane: false, restore_tabs: false, expand_rows_on_drag: true,
            exec_text_action: default_exec_text_action(), confirm_trash: false, show_delete_command: true,
            delete_key_bypasses_trash: false, media_automount: true, media_auto_open: true, media_autorun_ask: true,
            media_close_on_unmount: false, media_detect_content: true, text_beside_icons: false,
            session_tabs: vec![], session_active: 0,
            copy_name_pattern: String::new(), own_titlebar_wayland: true, cell_w_icons: 0, cell_h_icons: 0, cell_w_compact: 0, cell_h_compact: 0,
            cell_w_list: 0, cell_h_list: 0, cell_w_beside: 0, cell_h_beside: 0,
            start_in_last_folder: false, last_folder: String::new(), start_in_selected_folder: false, start_folder: String::new(), bottom_height: 0, symbolic_sidebar: false, symbolic_buttons: false, disabled_menu: vec![], gaveta_disabled_nemo: vec![], context_icons: "color".into(), nemo_compat: true, bulk_command: "bulky %F".into(), remember_folder_views: true, gtk_theme: String::new(), language: String::new(), archive_tool: default_archive_tool(), archive_format: default_archive_format(), archive_level: default_archive_level(), archive_custom_add: String::new(), archive_custom_extract: String::new(), archive_custom_extract_to: String::new(), mosaic_per_theme: false, toolbar_left: vec![], toolbar_right: vec![], hue_rainbow: true, corner_mode: "css".into(), corner_areas: Default::default(), corner_blends: Default::default(), category_remove_action: "ask".into(), text_font: String::new(), text_style: String::new(), text_size: 0.0, text_lines: 3, size_side: 0.0, size_menu: 0.0, size_icons: 0.0, panel_disabled: vec![], panel_shortcuts: vec![], plugins_enabled: vec![], mosaic: Mosaic::default(),
        }
    }
}

fn file() -> PathBuf { glib::user_config_dir().join("gaveta").join("config.toml") }

impl Settings {
    pub fn load() -> Self {
        std::fs::read_to_string(file()).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn save(&self) {
        let f = file();
        if let Some(d) = f.parent() { let _ = std::fs::create_dir_all(d); }
        if let Ok(t) = toml::to_string_pretty(self) { let _ = std::fs::write(f, t); }
    }
}

// Atalho personalizado do menu do ícone do Gaveta no painel.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct PanelShortcut { pub name: String, pub path: String }

// Posição (centro, em proporção do ícone) e escala do mosaico das pastas.
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(default)]
pub struct Mosaic { pub x: f32, pub y: f32, pub size: f32 }

impl Default for Mosaic {
    fn default() -> Self { Self { x: 0.5, y: 0.42, size: 1.0 } }
}

pub fn icon_theme_name() -> String {
    gtk::Settings::default().and_then(|s| s.gtk_icon_theme_name()).map(|s| s.to_string()).unwrap_or_default()
}

fn theme_file() -> Option<PathBuf> {
    let name = icon_theme_name();
    if name.is_empty() { return None; }
    [glib::home_dir().join(".icons").join(&name), glib::user_data_dir().join("icons").join(&name), PathBuf::from("/usr/share/icons").join(&name)]
        .into_iter().find(|d| d.is_dir()).map(|d| d.join("gaveta-mosaic.toml"))
}

impl Settings {
    pub fn mosaic_now(&self) -> Mosaic {
        if self.mosaic_per_theme {
            if let Some(m) = theme_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| toml::from_str(&t).ok()) { return m; }
        }
        self.mosaic
    }

    pub fn save_mosaic(&mut self, m: Mosaic) -> Result<String, String> {
        if !self.mosaic_per_theme { self.mosaic = m; self.save(); return Ok("config.toml".into()); }
        let text = toml::to_string_pretty(&m).map_err(|e| e.to_string())?;
        let first = theme_file().ok_or_else(|| crate::i18n::tr("unknown_icon_theme"))?;
        if std::fs::write(&first, &text).is_ok() { return Ok(first.display().to_string()); }
        let dir = glib::user_data_dir().join("icons").join(icon_theme_name());
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let f = dir.join("gaveta-mosaic.toml");
        std::fs::write(&f, text).map_err(|e| e.to_string())?;
        Ok(f.display().to_string())
    }
}

static SYSTEM_THEME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn apply_theme(name: &str) {
    let Some(s) = gtk::Settings::default() else { return };
    let sys = SYSTEM_THEME.get_or_init(|| s.gtk_theme_name().map(|t| t.to_string()).unwrap_or_default());
    let target = if name.is_empty() { sys.as_str() } else { name };
    if !target.is_empty() { s.set_gtk_theme_name(Some(target)); }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct FolderView {
    pub list_view: bool,
    #[serde(default)]
    pub compact: bool,
    #[serde(default)]
    pub zoom: Option<f64>, // só existe se o zoom foi alterado nesta pasta; senão vale o padrão do tipo de visualização
    #[serde(default)]
    pub sort: String, // papel de ordenação (vazio = nome)
    #[serde(default)]
    pub desc: bool,
    #[serde(default)]
    pub group: String, // "" = sem grupos, "same" = igual à ordenação, ou o papel
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]

pub struct FolderViews {
    pub folders: std::collections::BTreeMap<String, FolderView>,
}

fn folders_file() -> PathBuf { glib::user_config_dir().join("gaveta").join("folders.toml") }

#[allow(dead_code)]
impl FolderViews {
    pub fn load() -> Self {
        std::fs::read_to_string(folders_file()).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let f = folders_file();
        if let Some(d) = f.parent() { let _ = std::fs::create_dir_all(d); }
        if let Ok(t) = toml::to_string_pretty(self) { let _ = std::fs::write(f, t); }
    }
}

fn default_true() -> bool { true }
fn default_exec_text_action() -> String { "ask".into() }
fn default_folders_first() -> bool { true }
fn default_confirm_delete() -> bool { true }
fn default_single_click_open() -> bool { false }
fn default_show_col_size() -> bool { true }
fn default_show_col_modified() -> bool { true }
fn default_show_col_type() -> bool { true }
fn default_show_col_perms() -> bool { false }
fn default_show_thumbnails() -> bool { true }
fn default_max_thumb_mb() -> u32 { 16 }
fn default_count_folder_items() -> bool { true }
fn default_ctx_open_tab() -> bool { true }
fn default_ctx_copy_move() -> bool { true }
fn default_ctx_terminal() -> bool { true }
fn default_ctx_properties() -> bool { true }

// Botões que vêm desligados numa instalação nova (o usuário liga nas preferências da barra).
fn default_toolbar_hidden() -> Vec<String> {
    ["computer", "home", "toggle-location", "open-terminal", "new-folder"].iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_buttons_off_by_default() {
        let hidden = Settings::default().toolbar_hidden;
        for id in ["computer", "home", "toggle-location", "open-terminal", "new-folder"] {
            assert!(hidden.iter().any(|x| x == id), "{id} deveria vir desligado");
        }
        for id in ["go-previous", "search", "prefs"] {
            assert!(!hidden.iter().any(|x| x == id), "{id} deveria vir ligado");
        }
    }
}

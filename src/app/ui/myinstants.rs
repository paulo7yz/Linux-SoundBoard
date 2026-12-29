use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DropDown, Label, ListBox, Orientation, PolicyType,
    ScrolledWindow, SearchEntry, SelectionMode, StringList, ToggleButton,
};

use crate::app_state::AppState;
use crate::commands;

use super::myinstants_parser::{build_url, parse_instants, FeedRegion, InstantItem};
use super::sound_list::SoundList;

const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

enum WorkerEvent {
    SearchOk {
        request_id: u64,
        append: bool,
        page: u32,
        label: String,
        items: Vec<InstantItem>,
    },
    SearchErr {
        request_id: u64,
        error: String,
    },
    DownloadReady {
        item: InstantItem,
        path: PathBuf,
        play_now: bool,
        preview_only: bool,
        import_now: bool,
        target_tab_id: Option<String>,
        target_tab_label: String,
    },
    DownloadErr {
        title: String,
        error: String,
    },
}

#[derive(Clone)]
struct SearchState {
    query: String,
    region: FeedRegion,
    page: u32,
    seen_urls: HashSet<String>,
    downloaded_slugs: HashSet<String>,
}

#[derive(Clone)]
pub struct MyinstantsPanel {
    root: GtkBox,
}

impl MyinstantsPanel {
    pub fn new(state: Arc<AppState>, sound_list: SoundList) -> Self {
        let root = GtkBox::new(Orientation::Vertical, 8);
        root.set_margin_start(12);
        root.set_margin_end(12);
        root.set_margin_top(8);
        root.set_margin_bottom(8);
        root.set_vexpand(true);
        root.set_hexpand(true);

        // Row 1: Search + Buscar + Região + Parar
        let bar = GtkBox::new(Orientation::Horizontal, 6);
        let search = SearchEntry::new();
        search.set_hexpand(true);
        search.set_placeholder_text(Some(
            "Buscar som no Myinstants (ex.: vine boom, fah, risada)...",
        ));

        let btn_search = Button::with_label("Buscar");
        btn_search.add_css_class("suggested-action");

        let region_model = StringList::new(&["Em alta (BR)", "Global (US)", "Recentes"]);
        let region_dropdown = DropDown::new(Some(region_model), None::<gtk4::Expression>);
        region_dropdown.set_selected(0);
        region_dropdown.set_tooltip_text(Some("Lista rápida quando a busca está vazia"));

        let btn_stop = Button::with_label("Parar");
        btn_stop.add_css_class("destructive-action");

        bar.append(&search);
        bar.append(&btn_search);
        bar.append(&region_dropdown);
        bar.append(&btn_stop);
        root.append(&bar);

        // Row 2: Prévia só no fone + Aba de destino + Cache actions
        let controls = GtkBox::new(Orientation::Horizontal, 8);

        let toggle_preview = ToggleButton::with_label("🎧 Só eu (prévia)");
        toggle_preview.set_active(true);
        toggle_preview.set_tooltip_text(Some(
            "Ligado: toca só no seu fone (não vai pro mic virtual). Desligado: toca no fone + call.",
        ));

        let tab_label = Label::new(Some("Importar para:"));
        tab_label.add_css_class("dim-label");

        let tab_ids: Rc<RefCell<Vec<Option<String>>>> = Rc::new(RefCell::new(vec![None]));
        let tab_model = StringList::new(&["Geral (padrão)"]);
        let tab_dropdown = DropDown::new(Some(tab_model.clone()), None::<gtk4::Expression>);
        tab_dropdown.set_selected(0);

        let btn_refresh_tabs = Button::with_label("↻");
        btn_refresh_tabs.set_tooltip_text(Some("Atualizar lista de abas da biblioteca"));

        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let cache_label = Label::new(Some("Cache: 0 MB"));
        cache_label.add_css_class("dim-label");

        let btn_open_cache = Button::with_label("Pasta");
        btn_open_cache.set_tooltip_text(Some("Abrir ~/Músicas/Myinstants"));

        let btn_clear_cache = Button::with_label("Limpar");
        btn_clear_cache.set_tooltip_text(Some(
            "Apagar MP3s temporários da pasta Myinstants (não remove o que já foi importado)",
        ));

        controls.append(&toggle_preview);
        controls.append(&tab_label);
        controls.append(&tab_dropdown);
        controls.append(&btn_refresh_tabs);
        controls.append(&spacer);
        controls.append(&cache_label);
        controls.append(&btn_open_cache);
        controls.append(&btn_clear_cache);
        root.append(&controls);

        let status = Label::new(Some("Carregando sons em alta no Brasil..."));
        status.set_halign(Align::Start);
        status.add_css_class("dim-label");
        status.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        root.append(&status);

        let list = ListBox::new();
        list.set_selection_mode(SelectionMode::None);
        list.add_css_class("boxed-list");

        let scroller = ScrolledWindow::new();
        scroller.set_policy(PolicyType::Never, PolicyType::Automatic);
        scroller.set_vexpand(true);
        scroller.set_hexpand(true);
        scroller.set_child(Some(&list));
        root.append(&scroller);

        // Footer: pagination button
        let btn_load_more = Button::with_label("Carregar mais");
        btn_load_more.set_halign(Align::Center);
        btn_load_more.set_visible(false);
        root.append(&btn_load_more);

        let (tx, rx) = mpsc::channel::<WorkerEvent>();
        let latest_req_id = Arc::new(AtomicU64::new(0));
        let preview_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let save_buttons: Rc<RefCell<HashMap<String, Button>>> = Rc::new(RefCell::new(HashMap::new()));

        let search_state = Rc::new(RefCell::new(SearchState {
            query: String::new(),
            region: FeedRegion::Br,
            page: 1,
            seen_urls: HashSet::new(),
            downloaded_slugs: scan_downloaded_slugs(),
        }));

        // Populate destination tab selector from AppState.manual_tabs
        let refresh_tabs = {
            let st = Arc::clone(&state);
            let ids = Rc::clone(&tab_ids);
            let model = tab_model.clone();
            let dropdown = tab_dropdown.clone();
            move || {
                let current_id = ids
                    .borrow()
                    .get(dropdown.selected() as usize)
                    .cloned()
                    .flatten();
                while model.n_items() > 0 {
                    model.remove(0);
                }
                let mut new_ids: Vec<Option<String>> = vec![None];
                model.append("Geral (padrão)");
                let mut restore_idx = 0u32;
                let tabs = st.manual_tabs.lock();
                for tab in tabs.iter() {
                    if current_id.as_deref() == Some(tab.public_id.as_str()) {
                        restore_idx = new_ids.len() as u32;
                    }
                    new_ids.push(Some(tab.public_id.clone()));
                    model.append(&tab.name);
                }
                *ids.borrow_mut() = new_ids;
                dropdown.set_selected(restore_idx);
            }
        };
        refresh_tabs();
        update_cache_label(&cache_label);

        {
            let refresh = refresh_tabs.clone();
            btn_refresh_tabs.connect_clicked(move |_| refresh());
        }

        // Open / Clear cache buttons
        {
            let status_lbl = status.clone();
            btn_open_cache.connect_clicked(move |_| {
                let dir = downloads_dir();
                let _ = std::fs::create_dir_all(&dir);
                if let Err(e) = Command::new("xdg-open").arg(&dir).spawn() {
                    status_lbl.set_text(&format!("Falha ao abrir pasta: {e}"));
                }
            });
        }
        {
            let status_lbl = status.clone();
            let cache_lbl = cache_label.clone();
            let ss = Rc::clone(&search_state);
            btn_clear_cache.connect_clicked(move |_| {
                let dir = downloads_dir();
                let mut removed = 0usize;
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.extension().and_then(|e| e.to_str()) == Some("mp3")
                            && std::fs::remove_file(&p).is_ok()
                        {
                            removed += 1;
                        }
                    }
                }
                ss.borrow_mut().downloaded_slugs.clear();
                update_cache_label(&cache_lbl);
                status_lbl.set_text(&format!(
                    "Cache limpo ({removed} arquivo(s) removido(s) de ~/Músicas/Myinstants)."
                ));
            });
        }

        // Stop button -> stop virtual-mic playback AND headphone-only preview
        {
            let st = Arc::clone(&state);
            let status_lbl = status.clone();
            let pc = Arc::clone(&preview_child);
            btn_stop.connect_clicked(move |_| {
                st.player.stop_all();
                stop_preview(&pc);
                status_lbl.set_text("Reprodução parada.");
            });
        }

        // Trigger search helper with atomic request_id cancellation
        let trigger_search = {
            let tx = tx.clone();
            let status_lbl = status.clone();
            let req_counter = Arc::clone(&latest_req_id);
            let ss = Rc::clone(&search_state);
            let load_more_btn = btn_load_more.clone();
            move |query: String, region: FeedRegion, page: u32, append: bool| {
                let request_id = req_counter.fetch_add(1, Ordering::SeqCst) + 1;
                let q = query.trim().to_string();
                let (url, label) = build_url(region, &q, page);

                {
                    let mut s = ss.borrow_mut();
                    s.query = q;
                    s.region = region;
                    s.page = page;
                    if !append {
                        s.seen_urls.clear();
                    }
                }

                if append {
                    load_more_btn.set_sensitive(false);
                    status_lbl.set_text(&format!("Carregando página {page} de {label}..."));
                } else {
                    load_more_btn.set_visible(false);
                    status_lbl.set_text(&format!("Buscando {label}..."));
                }

                let tx_w = tx.clone();
                std::thread::spawn(move || match fetch_and_parse(&url) {
                    Ok(items) => {
                        let _ = tx_w.send(WorkerEvent::SearchOk {
                            request_id,
                            append,
                            page,
                            label,
                            items,
                        });
                    }
                    Err(error) => {
                        let _ = tx_w.send(WorkerEvent::SearchErr { request_id, error });
                    }
                });
            }
        };

        {
            let trigger = trigger_search.clone();
            let entry = search.clone();
            let reg = region_dropdown.clone();
            btn_search.connect_clicked(move |_| {
                trigger(
                    entry.text().to_string(),
                    FeedRegion::from_index(reg.selected()),
                    1,
                    false,
                );
            });
        }
        {
            let trigger = trigger_search.clone();
            let reg = region_dropdown.clone();
            search.connect_activate(move |entry| {
                trigger(
                    entry.text().to_string(),
                    FeedRegion::from_index(reg.selected()),
                    1,
                    false,
                );
            });
        }
        {
            let trigger = trigger_search.clone();
            let entry = search.clone();
            region_dropdown.connect_selected_notify(move |dd| {
                // Switching region refreshes feed immediately when search box is empty.
                if entry.text().trim().is_empty() {
                    trigger(String::new(), FeedRegion::from_index(dd.selected()), 1, false);
                }
            });
        }
        {
            let trigger = trigger_search.clone();
            let ss = Rc::clone(&search_state);
            btn_load_more.connect_clicked(move |_| {
                let (q, r, next_page) = {
                    let s = ss.borrow();
                    (s.query.clone(), s.region, s.page + 1)
                };
                trigger(q, r, next_page, true);
            });
        }

        // Poll worker channel on GTK main thread
        {
            let list_ui = list.clone();
            let status_ui = status.clone();
            let cache_lbl = cache_label.clone();
            let tx_rows = tx.clone();
            let st_ui = Arc::clone(&state);
            let sl_ui = sound_list.clone();
            let req_counter = Arc::clone(&latest_req_id);
            let ss = Rc::clone(&search_state);
            let load_more_btn = btn_load_more.clone();
            let preview_toggle = toggle_preview.clone();
            let tabs_ref = Rc::clone(&tab_ids);
            let tab_dd = tab_dropdown.clone();
            let pc = Arc::clone(&preview_child);
            let btns_map = Rc::clone(&save_buttons);

            glib::timeout_add_local(Duration::from_millis(60), move || {
                while let Ok(ev) = rx.try_recv() {
                    match ev {
                        WorkerEvent::SearchOk {
                            request_id,
                            append,
                            page,
                            label,
                            items,
                        } => {
                            // Drop stale responses if a newer search started.
                            if request_id != req_counter.load(Ordering::SeqCst) {
                                continue;
                            }
                            if !append {
                                clear_list(&list_ui);
                                btns_map.borrow_mut().clear();
                            }
                            let mut added = 0usize;
                            let mut s = ss.borrow_mut();
                            for item in items {
                                if !s.seen_urls.insert(item.mp3_url.clone()) {
                                    continue;
                                }
                                let already_saved = s.downloaded_slugs.contains(&item.slug);
                                let row = build_row(
                                    item,
                                    already_saved,
                                    tx_rows.clone(),
                                    status_ui.clone(),
                                    preview_toggle.clone(),
                                    Rc::clone(&tabs_ref),
                                    tab_dd.clone(),
                                    Rc::clone(&btns_map),
                                );
                                list_ui.append(&row);
                                added += 1;
                            }
                            let total = s.seen_urls.len();
                            drop(s);

                            load_more_btn.set_sensitive(true);
                            load_more_btn.set_visible(added >= 10);

                            if total == 0 {
                                status_ui.set_text(&format!("Nenhum som encontrado para {label}."));
                            } else if append {
                                status_ui.set_text(&format!(
                                    "Página {page} carregada: +{added} sons ({total} no total em {label})."
                                ));
                            } else {
                                status_ui.set_text(&format!(
                                    "{total} sons encontrados em {label}."
                                ));
                            }
                        }
                        WorkerEvent::SearchErr { request_id, error } => {
                            if request_id != req_counter.load(Ordering::SeqCst) {
                                continue;
                            }
                            load_more_btn.set_sensitive(true);
                            status_ui.set_text(&format!("Erro ao buscar no Myinstants: {error}"));
                        }
                        WorkerEvent::DownloadReady {
                            item,
                            path,
                            play_now,
                            preview_only,
                            import_now,
                            target_tab_id,
                            target_tab_label,
                        } => {
                            ss.borrow_mut().downloaded_slugs.insert(item.slug.clone());
                            update_cache_label(&cache_lbl);

                            let path_str = path.to_string_lossy().to_string();
                            if play_now {
                                if preview_only {
                                    match play_preview(&pc, &path) {
                                        Ok(_) => status_ui.set_text(&format!(
                                            "🎧 Prévia só no fone: \"{}\".",
                                            item.title
                                        )),
                                        Err(e) => status_ui.set_text(&format!(
                                            "Erro na prévia de \"{}\": {e}",
                                            item.title
                                        )),
                                    }
                                } else {
                                    stop_preview(&pc);
                                    let sid = format!("myinstants:{}", item.slug);
                                    match st_ui.player.play(&sid, &path_str, 1.0, None, None) {
                                        Ok(_) => status_ui.set_text(&format!(
                                            "🔊 Tocando na call + fone: \"{}\".",
                                            item.title
                                        )),
                                        Err(e) => status_ui.set_text(&format!(
                                            "Erro ao tocar \"{}\": {e}",
                                            item.title
                                        )),
                                    }
                                }
                            }
                            if import_now {
                                let title = item.title.clone();
                                let status_done = status_ui.clone();
                                let sl_done = sl_ui.clone();
                                let btn_done = btns_map.borrow().get(&item.slug).cloned();
                                let res = commands::import_files_to_tab_with_store_async(
                                    vec![path_str],
                                    target_tab_id,
                                    Arc::clone(&st_ui.config),
                                    st_ui.library.clone(),
                                    st_ui.loudness_coordinators.clone(),
                                    move |r| match r {
                                        Ok(n) => {
                                            sl_done.refresh_from_state();
                                            if let Some(btn) = btn_done {
                                                btn.set_label("✓ Na biblioteca");
                                            }
                                            status_done.set_text(&format!(
                                                "\"{title}\" salvo em \"{target_tab_label}\" (+{n})."
                                            ));
                                        }
                                        Err(e) => {
                                            status_done.set_text(&format!(
                                                "Baixado, mas falhou ao importar \"{title}\": {e}"
                                            ));
                                        }
                                    },
                                );
                                if let Err(e) = res {
                                    status_ui.set_text(&format!(
                                        "Baixado, mas falhou ao agendar importação: {e}"
                                    ));
                                }
                            }
                        }
                        WorkerEvent::DownloadErr { title, error } => {
                            status_ui.set_text(&format!("Erro ao baixar \"{title}\": {error}"));
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
        }

        // Load BR trending automatically once on startup
        trigger_search(String::new(), FeedRegion::Br, 1, false);

        Self { root }
    }

    pub fn widget(&self) -> &GtkBox {
        &self.root
    }
}

fn clear_list(list: &ListBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}

fn build_row(
    item: InstantItem,
    already_saved: bool,
    tx: mpsc::Sender<WorkerEvent>,
    status: Label,
    preview_toggle: ToggleButton,
    tab_ids: Rc<RefCell<Vec<Option<String>>>>,
    tab_dropdown: DropDown,
    save_buttons: Rc<RefCell<HashMap<String, Button>>>,
) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_margin_start(10);
    row.set_margin_end(10);
    row.set_margin_top(6);
    row.set_margin_bottom(6);

    let title = Label::new(Some(&item.title));
    title.set_hexpand(true);
    title.set_halign(Align::Start);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row.append(&title);

    let btn_play = Button::with_label("▶ Tocar");
    let save_label = if already_saved {
        "✓ Baixado"
    } else {
        "⬇ Baixar"
    };
    let btn_save = Button::with_label(save_label);
    btn_save.add_css_class("suggested-action");
    save_buttons
        .borrow_mut()
        .insert(item.slug.clone(), btn_save.clone());

    {
        let item_c = item.clone();
        let tx_c = tx.clone();
        let status_c = status.clone();
        btn_play.connect_clicked(move |_| {
            let preview_only = preview_toggle.is_active();
            status_c.set_text(&format!("Preparando \"{}\"...", item_c.title));
            spawn_download(
                item_c.clone(),
                true,
                preview_only,
                false,
                None,
                String::new(),
                tx_c.clone(),
            );
        });
    }
    {
        let item_c = item.clone();
        let tx_c = tx;
        let status_c = status;
        btn_save.connect_clicked(move |_| {
            let idx = tab_dropdown.selected() as usize;
            let target_tab_id = tab_ids.borrow().get(idx).cloned().flatten();
            let target_tab_label = tab_dropdown
                .selected_item()
                .and_then(|obj| obj.downcast::<gtk4::StringObject>().ok())
                .map(|s| s.string().to_string())
                .unwrap_or_else(|| "Geral".to_string());
            status_c.set_text(&format!("Baixando \"{}\"...", item_c.title));
            spawn_download(
                item_c.clone(),
                false,
                false,
                true,
                target_tab_id,
                target_tab_label,
                tx_c.clone(),
            );
        });
    }

    row.append(&btn_play);
    row.append(&btn_save);
    row
}

fn spawn_download(
    item: InstantItem,
    play_now: bool,
    preview_only: bool,
    import_now: bool,
    target_tab_id: Option<String>,
    target_tab_label: String,
    tx: mpsc::Sender<WorkerEvent>,
) {
    std::thread::spawn(move || {
        let dir = downloads_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            let _ = tx.send(WorkerEvent::DownloadErr {
                title: item.title,
                error: e.to_string(),
            });
            return;
        }
        let target = dir.join(format!("{}.mp3", item.slug));
        if !target.exists() || target.metadata().map(|m| m.len()).unwrap_or(0) == 0 {
            let out = Command::new("curl")
                .args([
                    "-fsSL",
                    "--max-time",
                    "20",
                    "-A",
                    USER_AGENT,
                    "-o",
                    &target.to_string_lossy(),
                    &item.mp3_url,
                ])
                .output();
            match out {
                Ok(o) if o.status.success() => {}
                Ok(o) => {
                    let _ = std::fs::remove_file(&target);
                    let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    let _ = tx.send(WorkerEvent::DownloadErr {
                        title: item.title,
                        error: if msg.is_empty() {
                            format!("curl saiu com {}", o.status)
                        } else {
                            msg
                        },
                    });
                    return;
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::DownloadErr {
                        title: item.title,
                        error: e.to_string(),
                    });
                    return;
                }
            }
        }
        let _ = tx.send(WorkerEvent::DownloadReady {
            item,
            path: target,
            play_now,
            preview_only,
            import_now,
            target_tab_id,
            target_tab_label,
        });
    });
}

fn play_preview(slot: &Arc<Mutex<Option<Child>>>, path: &PathBuf) -> Result<(), String> {
    stop_preview(slot);
    // Use GStreamer's gst-play-1.0 (default output sink, bypassing virtual_mic),
    // falling back to ffplay if unavailable.
    let child = Command::new("gst-play-1.0")
        .args(["--quiet", "--no-interactive"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .or_else(|_| {
            Command::new("ffplay")
                .args(["-nodisp", "-autoexit", "-loglevel", "quiet"])
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        })
        .map_err(|e| format!("falha ao iniciar player de prévia: {e}"))?;
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(child);
    }
    Ok(())
}

fn stop_preview(slot: &Arc<Mutex<Option<Child>>>) {
    if let Ok(mut guard) = slot.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn downloads_dir() -> PathBuf {
    dirs::audio_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("Myinstants")
}

fn scan_downloaded_slugs() -> HashSet<String> {
    let mut set = HashSet::new();
    if let Ok(entries) = std::fs::read_dir(downloads_dir()) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("mp3") {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    set.insert(stem.to_string());
                }
            }
        }
    }
    set
}

fn update_cache_label(label: &Label) {
    let mut count = 0usize;
    let mut bytes = 0u64;
    if let Ok(entries) = std::fs::read_dir(downloads_dir()) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("mp3") {
                if let Ok(meta) = p.metadata() {
                    count += 1;
                    bytes += meta.len();
                }
            }
        }
    }
    let mb = bytes as f64 / (1024.0 * 1024.0);
    label.set_text(&format!("Cache: {mb:.1} MB ({count})"));
}

fn fetch_and_parse(url: &str) -> Result<Vec<InstantItem>, String> {
    let out = Command::new("curl")
        .args(["-fsSL", "--max-time", "15", "-A", USER_AGENT, url])
        .output()
        .map_err(|e| format!("falha ao rodar curl: {e}"))?;
    if !out.status.success() {
        return Err(format!("HTTP/curl erro ({})", out.status));
    }
    let html = String::from_utf8_lossy(&out.stdout);
    Ok(parse_instants(&html))
}

use std::path::PathBuf;
use std::process::Command;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Label, ListBox, Orientation, PolicyType, ScrolledWindow,
    SearchEntry, SelectionMode,
};

use crate::app_state::AppState;
use crate::commands;

use super::sound_list::SoundList;

const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

#[derive(Clone, Debug)]
struct InstantItem {
    title: String,
    mp3_url: String,
    slug: String,
}

enum WorkerEvent {
    SearchOk {
        label: String,
        items: Vec<InstantItem>,
    },
    SearchErr(String),
    DownloadReady {
        item: InstantItem,
        path: PathBuf,
        play_now: bool,
        import_now: bool,
    },
    DownloadErr {
        title: String,
        error: String,
    },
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

        // Top toolbar: Search + Buscar + Em alta (BR) + Parar
        let bar = GtkBox::new(Orientation::Horizontal, 6);
        let search = SearchEntry::new();
        search.set_hexpand(true);
        search.set_placeholder_text(Some("Buscar som no Myinstants (ex.: vine boom, fah, risada)..."));

        let btn_search = Button::with_label("Buscar");
        btn_search.add_css_class("suggested-action");

        let btn_trending = Button::with_label("Em alta (BR)");
        let btn_stop = Button::with_label("Parar");
        btn_stop.add_css_class("destructive-action");

        bar.append(&search);
        bar.append(&btn_search);
        bar.append(&btn_trending);
        bar.append(&btn_stop);
        root.append(&bar);

        let status = Label::new(Some("Clique em \"Em alta (BR)\" ou busque um meme acima."));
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

        let (tx, rx) = mpsc::channel::<WorkerEvent>();

        // Stop button -> stop all playback
        {
            let st = Arc::clone(&state);
            let status_lbl = status.clone();
            btn_stop.connect_clicked(move |_| {
                st.player.stop_all();
                status_lbl.set_text("Reprodução parada.");
            });
        }

        // Trigger search helper
        let trigger_search = {
            let tx = tx.clone();
            let status_lbl = status.clone();
            move |query: String| {
                let q = query.trim().to_string();
                let (url, label) = if q.is_empty() {
                    (
                        "https://www.myinstants.com/pt/index/br/".to_string(),
                        "Em alta (BR)".to_string(),
                    )
                } else {
                    (
                        format!(
                            "https://www.myinstants.com/pt/search/?name={}",
                            percent_encode(&q)
                        ),
                        format!("busca \"{q}\""),
                    )
                };
                status_lbl.set_text(&format!("Buscando {label}..."));
                let tx_w = tx.clone();
                std::thread::spawn(move || match fetch_and_parse(&url) {
                    Ok(items) => {
                        let _ = tx_w.send(WorkerEvent::SearchOk { label, items });
                    }
                    Err(e) => {
                        let _ = tx_w.send(WorkerEvent::SearchErr(e));
                    }
                });
            }
        };

        {
            let trigger = trigger_search.clone();
            let entry = search.clone();
            btn_search.connect_clicked(move |_| {
                trigger(entry.text().to_string());
            });
        }
        {
            let trigger = trigger_search.clone();
            search.connect_activate(move |entry| {
                trigger(entry.text().to_string());
            });
        }
        {
            let trigger = trigger_search.clone();
            btn_trending.connect_clicked(move |_| {
                trigger(String::new());
            });
        }

        // Poll worker channel on GTK main thread
        {
            let list_ui = list.clone();
            let status_ui = status.clone();
            let tx_rows = tx.clone();
            let st_ui = Arc::clone(&state);
            let sl_ui = sound_list.clone();
            glib::timeout_add_local(Duration::from_millis(60), move || {
                while let Ok(ev) = rx.try_recv() {
                    match ev {
                        WorkerEvent::SearchOk { label, items } => {
                            clear_list(&list_ui);
                            let count = items.len();
                            if count == 0 {
                                status_ui.set_text(&format!("Nenhum som encontrado para {label}."));
                            } else {
                                status_ui.set_text(&format!(
                                    "{count} sons encontrados em {label} (salvos em ~/Músicas/Myinstants)."
                                ));
                                for item in items {
                                    let row = build_row(item, tx_rows.clone(), status_ui.clone());
                                    list_ui.append(&row);
                                }
                            }
                        }
                        WorkerEvent::SearchErr(err) => {
                            status_ui.set_text(&format!("Erro ao buscar no Myinstants: {err}"));
                        }
                        WorkerEvent::DownloadReady {
                            item,
                            path,
                            play_now,
                            import_now,
                        } => {
                            let path_str = path.to_string_lossy().to_string();
                            if play_now {
                                let sid = format!("myinstants:{}", item.slug);
                                match st_ui.player.play(&sid, &path_str, 1.0, None, None) {
                                    Ok(_) => status_ui.set_text(&format!(
                                        "Tocando \"{}\" (fone + mic virtual).",
                                        item.title
                                    )),
                                    Err(e) => status_ui.set_text(&format!(
                                        "Erro ao tocar \"{}\": {e}",
                                        item.title
                                    )),
                                }
                            }
                            if import_now {
                                let title = item.title.clone();
                                let status_done = status_ui.clone();
                                let sl_done = sl_ui.clone();
                                let res = commands::import_files_to_tab_with_store_async(
                                    vec![path_str],
                                    None,
                                    Arc::clone(&st_ui.config),
                                    st_ui.library.clone(),
                                    st_ui.loudness_coordinators.clone(),
                                    move |r| match r {
                                        Ok(n) => {
                                            sl_done.refresh_from_state();
                                            status_done.set_text(&format!(
                                                "\"{title}\" baixado e adicionado à Biblioteca (+{n})."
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
        trigger_search(String::new());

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

fn build_row(item: InstantItem, tx: mpsc::Sender<WorkerEvent>, status: Label) -> GtkBox {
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
    let btn_save = Button::with_label("⬇ Baixar");
    btn_save.add_css_class("suggested-action");

    {
        let item_c = item.clone();
        let tx_c = tx.clone();
        let status_c = status.clone();
        btn_play.connect_clicked(move |_| {
            status_c.set_text(&format!("Preparando \"{}\"...", item_c.title));
            spawn_download(item_c.clone(), true, false, tx_c.clone());
        });
    }
    {
        let item_c = item.clone();
        let tx_c = tx;
        let status_c = status;
        btn_save.connect_clicked(move |_| {
            status_c.set_text(&format!("Baixando \"{}\"...", item_c.title));
            spawn_download(item_c.clone(), false, true, tx_c.clone());
        });
    }

    row.append(&btn_play);
    row.append(&btn_save);
    row
}

fn spawn_download(
    item: InstantItem,
    play_now: bool,
    import_now: bool,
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
            import_now,
        });
    });
}

fn downloads_dir() -> PathBuf {
    dirs::audio_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("Myinstants")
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

fn parse_instants(html: &str) -> Vec<InstantItem> {
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut pos = 0;

    let marker = "onclick=\"play('";
    while let Some(rel) = html[pos..].find(marker) {
        let start = pos + rel + marker.len();
        let Some(end_rel) = html[start..].find('\'') else {
            break;
        };
        let mp3_path = &html[start..start + end_rel];
        pos = start + end_rel;

        if !mp3_path.starts_with("/media/sounds/") || !mp3_path.ends_with(".mp3") {
            continue;
        }
        // Find adjacent instant-link title within next ~1200 bytes (aligned to UTF-8 char boundary)
        let mut window_end = (pos + 1200).min(html.len());
        while window_end < html.len() && !html.is_char_boundary(window_end) {
            window_end += 1;
        }
        let window = &html[pos..window_end];
        let Some(cls_rel) = window.find("class=\"instant-link") else {
            continue;
        };
        let after_cls = &window[cls_rel..];
        let Some(gt_rel) = after_cls.find('>') else {
            continue;
        };
        let text_start = gt_rel + 1;
        let Some(lt_rel) = after_cls[text_start..].find("</a>") else {
            continue;
        };
        let raw_title = &after_cls[text_start..text_start + lt_rel];
        let title = decode_html_entities(raw_title.trim());
        if title.is_empty() {
            continue;
        }
        let mp3_url = format!("https://www.myinstants.com{mp3_path}");
        if !seen.insert(mp3_url.clone()) {
            continue;
        }
        let raw_slug = mp3_path
            .rsplit('/')
            .next()
            .unwrap_or("sound.mp3")
            .trim_end_matches(".mp3");
        let slug = sanitize_slug(raw_slug);
        items.push(InstantItem {
            title,
            mp3_url,
            slug,
        });
    }
    items
}

fn sanitize_slug(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        "sound".to_string()
    } else {
        out
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&nbsp;", " ")
}

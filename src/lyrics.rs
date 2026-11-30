//! Lirik tersinkron dari beberapa sumber. Lirik berwaktu per kata didahulukan (tampil gaya karaoke), lalu
//! lirik berwaktu per baris; sumber yang hanya memberi teks tanpa waktu tidak dipakai, karena pill butuh
//! waktu untuk tahu baris mana yang sedang dinyanyikan.
//! Tiap sumber ditulis dari dokumentasi atau bentuk jawabannya sendiri.
use crate::{net, settings};
use windows::{
    Data::Json::{JsonArray, JsonObject},
    core::HSTRING,
};

/// Waktu satu kata: mulai dan selesai (ms), lalu batas akhir kata itu di dalam teks barisnya (indeks byte).
pub type Word = (i64, i64, usize);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// waktu mulai dalam ms
    pub at: i64,
    pub text: String,
    /// kosong kalau sumbernya hanya punya waktu per baris
    pub words: Vec<Word>,
}

/// Lirik yang ditemukan, beserta kredit yang diminta sumbernya.
pub struct Found {
    pub lines: Vec<Line>,
    /// nama sumber dan halaman yang dibuka saat kreditnya diklik
    pub source: &'static str,
    pub link: String,
    /// pengirim lirik dan halamannya (Unison mewajibkan keduanya dicantumkan)
    pub by: Option<(String, String)>,
}

/// Lagu yang dicari. Windows hanya memberi judul, artis, album, dan durasi; tidak ada ID lagu.
struct Query {
    title: String,
    artist: String,
    album: String,
    dur_s: i64,
}

/// Hasil satu sumber: baris, tautan kredit, dan pengirim kalau ada.
type Hit = (Vec<Line>, String, Option<(String, String)>);

pub struct Source {
    /// nama pendek untuk menyimpan urutan
    pub key: &'static str,
    /// nama setting yang menyalakan sumber ini
    pub flag: &'static str,
    pub name: &'static str,
    fetch: fn(&Query) -> Option<Hit>,
}

/// Urutan bawaan. Urutan pilihan user disimpan di setting "Lyrics.Order".
pub const SOURCES: [Source; 9] = [
    Source { key: "lrcred", flag: "Lyrics.lrcred", name: "lrc.red", fetch: lrc_red },
    Source { key: "better", flag: "Lyrics.better", name: "Better Lyrics", fetch: better_lyrics },
    Source { key: "portato", flag: "Lyrics.portato", name: "Better Lyrics Portato (QQ Music)", fetch: portato },
    Source { key: "paxsenix", flag: "Lyrics.paxsenix", name: "PaxSenix (Apple Music)", fetch: paxsenix },
    Source { key: "lyricsplus", flag: "Lyrics.lyricsplus", name: "LyricsPlus", fetch: lyrics_plus },
    Source { key: "unison", flag: "Lyrics.unison", name: "Unison", fetch: unison },
    Source { key: "ytmusic", flag: "Lyrics.ytmusic", name: "YouTube Music", fetch: youtube_music },
    Source { key: "kugou", flag: "Lyrics.kugou", name: "KuGou", fetch: kugou },
    Source { key: "lrclib", flag: "Lyrics.lrclib", name: "LRCLIB", fetch: lrclib },
];

/// Batas waktu tiap permintaan: sumber yang lambat dilewati supaya sumber berikutnya segera dicoba.
const WAIT_MS: i32 = 4000;
/// Selisih durasi terbesar yang masih dianggap rekaman yang sama; lebih dari itu waktunya tidak akan pas.
const NEAR_S: f64 = 3.0;

/// Semua sumber dalam urutan pilihan user; yang belum tercatat mengikuti urutan bawaan di belakang.
pub fn ordered() -> Vec<&'static Source> {
    let saved = settings::string("Lyrics.Order");
    let mut list: Vec<&Source> = saved.split(',').filter_map(|k| SOURCES.iter().find(|s| s.key == k.trim())).collect();
    list.dedup_by_key(|s| s.key);
    for s in &SOURCES {
        if !list.iter().any(|l| l.key == s.key) {
            list.push(s);
        }
    }
    list
}

/// Geser sumber ke-`index` satu langkah (dir -1 = naik) dan simpan urutannya.
pub fn move_source(index: usize, dir: i32) {
    let mut list = ordered();
    let to = index as i32 + dir;
    if index < list.len() && to >= 0 && (to as usize) < list.len() {
        list.swap(index, to as usize);
        settings::set_string("Lyrics.Order", &list.iter().map(|s| s.key).collect::<Vec<_>>().join(","));
    }
}

fn enabled() -> Vec<&'static Source> {
    ordered().into_iter().filter(|s| settings::flag(s.flag, true)).collect()
}

/// Ringkasan urutan dan sumber yang menyala. Ikut dalam kunci cache supaya lirik dicari ulang saat berubah.
pub fn signature() -> String {
    enabled().iter().map(|s| s.key).collect::<Vec<_>>().join(",") + &settings::string("Lyrics.Contact")
}

/// Sumber dicoba berurutan. Sumber pertama yang punya waktu per kata langsung dipakai dan pencarian selesai.
/// Lirik yang hanya berwaktu per baris diserahkan dulu supaya segera tampil, lalu sumber berikutnya tetap
/// dicoba untuk mencari yang berwaktu per kata. `found` dipanggil untuk tiap hasil yang lebih baik.
/// Mengembalikan false kalau tidak ada sumber yang punya lirik berwaktu.
/// Memblokir; panggil dari thread sendiri.
pub fn fetch(title: &str, artist: &str, album: &str, dur_s: i64, mut found: impl FnMut(Found)) -> bool {
    let q = Query { title: clean_title(title), artist: clean_artist(artist).to_string(), album: album.trim().to_string(), dur_s };
    let mut have_lines = false;
    for s in enabled() {
        let Some((lines, link, by)) = (s.fetch)(&q) else { continue };
        // satu baris saja hampir pasti bukan lirik tersinkron (keterangan instrumental, judul)
        if lines.iter().filter(|l| !l.text.is_empty()).count() < 2 {
            continue;
        }
        let by_word = lines.iter().any(|l| !l.words.is_empty());
        if by_word || !have_lines {
            found(Found { lines, source: s.name, link, by });
        }
        if by_word {
            return true;
        }
        have_lines = true;
    }
    have_lines
}

// ---------- pembantu ----------

fn http(url: &str) -> Option<String> {
    net::get_with(url, net::USER_AGENT, WAIT_MS)
}

fn object(url: &str) -> Option<JsonObject> {
    JsonObject::Parse(&HSTRING::from(http(url)?)).ok()
}

fn text(o: &JsonObject, name: &str) -> Option<String> {
    Some(o.GetNamedString(&HSTRING::from(name)).ok()?.to_string())
}

fn number(o: &JsonObject, name: &str) -> Option<f64> {
    o.GetNamedNumber(&HSTRING::from(name)).ok()
}

fn array(o: &JsonObject, name: &str) -> Option<JsonArray> {
    o.GetNamedArray(&HSTRING::from(name)).ok()
}

fn objects(a: &JsonArray) -> Vec<JsonObject> {
    (0..a.Size().unwrap_or(0)).filter_map(|i| a.GetObjectAt(i).ok()).collect()
}

/// Dua nama dianggap sama kalau huruf dan angkanya sama, atau yang satu memuat yang lain
/// ("Lagu" dan "Lagu (Remastered)", "Artis" dan "Artis & Tamu").
fn same(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let (a, b) = (norm(a), norm(b));
    !a.is_empty() && !b.is_empty() && (a == b || a.contains(&b) || b.contains(&a))
}

/// Parameter yang dipakai API Better Lyrics (lirik Apple, QQ, dan KuGou): judul, artis, album, durasi.
fn better_query(q: &Query) -> String {
    format!("s={}&a={}&al={}&d={}", net::escape(&q.title), net::escape(&q.artist), net::escape(&q.album), q.dur_s)
}

/// "&amp;" dan kawan-kawannya di dalam XML.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|&e| e <= 8) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let ch = match name {
            "amp" => Some('&'),
            "apos" => Some('\''),
            "quot" => Some('"'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            _ => name
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => out.push(c),
            None => out.push_str(&rest[..=end]),
        }
        rest = &rest[end + 1..];
    }
    out + rest
}

/// Menyusun satu baris dari potongan-potongan teks sumber, sambil mencatat di mana tiap kata berakhir.
#[derive(Default)]
struct Builder {
    text: String,
    words: Vec<Word>,
    /// potongan sebelumnya diakhiri spasi
    gap: bool,
}

impl Builder {
    /// `timing` = (mulai, selesai) kalau potongan ini satu kata atau suku kata berwaktu. Spasi di awal dan
    /// akhir potongan menentukan apakah ia menyambung ke kata sebelumnya ("ber" + "nyanyi") atau tidak.
    fn push(&mut self, piece: &str, timing: Option<(i64, i64)>) {
        let core = piece.split_whitespace().collect::<Vec<_>>().join(" ");
        if core.is_empty() {
            self.gap |= !piece.is_empty();
            return;
        }
        if (self.gap || piece.starts_with(char::is_whitespace)) && !self.text.is_empty() {
            self.text.push(' ');
        }
        self.text.push_str(&core);
        self.gap = piece.ends_with(char::is_whitespace);
        if let Some((start, end)) = timing {
            self.words.push((start, end, self.text.len()));
        }
    }

    fn line(self, at: i64) -> Line {
        Line { at, text: self.text, words: self.words }
    }
}

/// Urutkan menurut waktu dan lengkapi waktu selesai kata yang tidak diketahui (LRC hanya mencatat mulainya):
/// sampai kata berikutnya, atau sampai baris berikutnya untuk kata terakhir.
fn tidy(mut lines: Vec<Line>) -> Vec<Line> {
    lines.sort_by_key(|l| l.at);
    let starts: Vec<i64> = lines.iter().map(|l| l.at).collect();
    for (i, line) in lines.iter_mut().enumerate() {
        let line_end = starts.get(i + 1).copied();
        for w in 0..line.words.len() {
            let (start, end, _) = line.words[w];
            if end <= start {
                let next = line.words.get(w + 1).map(|n| n.0).or(line_end).filter(|n| *n > start);
                line.words[w].1 = next.unwrap_or(start + 400).min(start + 5000);
            }
        }
    }
    lines
}

// ---------- parser ----------

/// LRC biasa (`[mm:ss.xx]teks`) dan LRC "enhanced" yang menyisipkan waktu per kata (`<mm:ss.xx>kata`).
pub fn parse_lrc(src: &str) -> Vec<Line> {
    let mut out = Vec::new();
    for raw in src.lines() {
        let mut rest = raw.trim();
        let mut stamps = Vec::new();
        while let Some((tag, tail)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            // tag yang bukan waktu, misalnya [ar:Artis], adalah metadata
            let Some(ms) = stamp(tag) else { break };
            stamps.push(ms);
            rest = tail.trim_start();
        }
        if stamps.is_empty() {
            continue;
        }
        // tiap <waktu> memulai satu kata, yang selesai di <waktu> berikutnya (0 = belum diketahui)
        let mut b = Builder::default();
        let mut open: Option<i64> = None;
        loop {
            let tag = word_tag(rest);
            b.push(&rest[..tag.map_or(rest.len(), |t| t.0)], open.map(|start| (start, tag.map_or(0, |t| t.2))));
            let Some((_, end, ms)) = tag else { break };
            (open, rest) = (Some(ms), &rest[end..]);
        }
        let line = b.line(0);
        out.extend(stamps.into_iter().map(|at| Line { at, ..line.clone() }));
    }
    tidy(out)
}

fn stamp(tag: &str) -> Option<i64> {
    let (m, s) = tag.split_once(':')?;
    let (s, frac) = s.split_once(['.', ':']).unwrap_or((s, "0"));
    let unit = match frac.len() {
        1 => 100,
        2 => 10,
        3 => 1,
        _ => return None,
    };
    Some(m.parse::<i64>().ok()? * 60_000 + s.parse::<i64>().ok()? * 1000 + frac.parse::<i64>().ok()? * unit)
}

/// Tag waktu per kata pertama di `s`: (awal tag, sesudah tag, waktu). "<" yang bukan tag waktu dilewati.
fn word_tag(s: &str) -> Option<(usize, usize, i64)> {
    let mut from = 0;
    while let Some(i) = s[from..].find('<').map(|i| from + i) {
        if let Some(j) = s[i..].find('>')
            && let Some(ms) = stamp(&s[i + 1..i + j])
        {
            return Some((i, i + j + 1, ms));
        }
        from = i + 1;
    }
    None
}

/// "1:02:03.5", "2:03.456", atau "63.4" (boleh berakhiran "s") -> milidetik.
fn clock(v: &str) -> Option<i64> {
    let mut total = 0.0;
    for part in v.trim().trim_end_matches('s').split(':') {
        total = total * 60.0 + part.parse::<f64>().ok()?;
    }
    Some((total * 1000.0).round() as i64)
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    tag.split_once(&format!(" {name}=\"")).and_then(|(_, v)| v.split('"').next())
}

/// TTML (format lirik Apple Music): tiap `<p begin="...">` adalah satu baris, dan tiap `<span begin end>`
/// di dalamnya satu kata atau suku kata. Hanya `<body>` yang dibaca; `<head>` bisa memuat terjemahan.
pub fn parse_ttml(src: &str) -> Vec<Line> {
    let mut rest = src.find("<body").map_or(src, |i| &src[i..]);
    let mut out = Vec::new();
    while let Some(i) = rest.find("<p ") {
        let Some(open_end) = rest[i..].find('>').map(|j| i + j) else { break };
        let Some(close) = rest[open_end..].find("</p>").map(|j| open_end + j) else { break };
        if let Some(at) = attr(&rest[i..open_end], "begin").and_then(clock) {
            let mut b = Builder::default();
            // waktu <span> yang sedang terbuka, dari luar ke dalam; teks memakai waktu span terdekat
            let mut spans: Vec<Option<(i64, i64)>> = Vec::new();
            let mut inner = &rest[open_end + 1..close];
            loop {
                let lt = inner.find('<').unwrap_or(inner.len());
                b.push(&unescape(&inner[..lt]), spans.iter().rev().find_map(|t| *t));
                let Some(gt) = inner[lt..].find('>') else { break };
                let tag = &inner[lt + 1..lt + gt];
                if tag.starts_with('/') {
                    spans.pop();
                } else if !tag.ends_with('/') {
                    spans.push(attr(tag, "begin").and_then(clock).zip(attr(tag, "end").and_then(clock)));
                }
                inner = &inner[lt + gt + 1..];
            }
            out.push(b.line(at));
        }
        rest = &rest[close + 4..];
    }
    tidy(out)
}

/// QRC (format lirik QQ Music) di dalam atribut XML `LyricContent`: baris `[mulaiMs,durasiMs]` diikuti
/// kata-kata berbentuk `teks(mulaiMs,durasiMs)`. Baris-baris pertama biasanya kredit, bukan lirik.
pub fn parse_qrc(xml: &str) -> Vec<Line> {
    let Some(content) = xml.split_once("LyricContent=\"").and_then(|(_, v)| v.split('"').next()) else { return Vec::new() };
    let mut out: Vec<Line> = Vec::new();
    for raw in unescape(content).lines() {
        let Some((head, body)) = raw.trim().strip_prefix('[').and_then(|r| r.split_once(']')) else { continue };
        let Some(at) = head.split_once(',').and_then(|(start, _)| start.parse::<i64>().ok()) else { continue };
        let mut b = Builder::default();
        let mut rest = body;
        // tiap potongan teks diikuti "(mulai,durasi)"; kurung yang bukan waktu adalah bagian dari teks
        let mut from = 0;
        while let Some(i) = rest[from..].find('(').map(|i| from + i) {
            let timing = rest[i..].find(')').and_then(|j| {
                let (start, dur) = rest[i + 1..i + j].split_once(',')?;
                Some((start.parse::<i64>().ok()?, dur.parse::<i64>().ok()?, i + j + 1))
            });
            match timing {
                Some((start, dur, after)) => {
                    b.push(&rest[..i], Some((start, start + dur)));
                    (rest, from) = (&rest[after..], 0);
                }
                None => from = i + 1,
            }
        }
        b.push(rest, None);
        out.push(b.line(at));
    }
    let mut out = tidy(out);
    // kredit di awal: "Judul - Artis", "Lyrics by: ...", "Composed by：..."
    let credits = out.iter().take(8).take_while(|l| l.text.contains([':', '\u{FF1A}']) || l.text.contains(" - ")).count();
    out.drain(..credits);
    out
}

// ---------- sumber ----------

/// lrc.red (https://lrc.red/api): cari lagu, lalu ambil LRC-nya lewat ISRC.
fn lrc_red(q: &Query) -> Option<Hit> {
    // lrc.red mewajibkan User-Agent berisi nama app, tautan, dan email kontak. Tanpa email dari user
    // (Settings > Lyrics), sumber ini dilewati daripada melanggar syaratnya.
    let email = settings::string("Lyrics.Contact");
    if !email.contains('@') {
        return None;
    }
    let agent = format!("Ponian/0.1 (+https://github.com/meyyy-git/ponian; {})", email.trim());
    let get = |url: String| net::get_with(&url, &agent, WAIT_MS);
    let found = JsonObject::Parse(&HSTRING::from(get(format!("https://lrc.red/search.json?q={}", net::escape(&format!("{} {}", q.title, q.artist))))?)).ok()?;
    let isrc = objects(&array(&found, "hits")?).into_iter().find_map(|hit| {
        // shortcut: satuan `duration` tidak disebut di dokumentasi; nilai besar dianggap milidetik.
        let dur = number(&hit, "duration").map(|d| if d > 10_000.0 { d / 1000.0 } else { d });
        let matches = same(&text(&hit, "title")?, &q.title) && same(&text(&hit, "artist")?, &q.artist) && dur.is_none_or(|d| (d - q.dur_s as f64).abs() <= NEAR_S);
        matches.then(|| text(&hit, "isrc")).flatten()
    })?;
    Some((parse_lrc(&get(format!("https://lrc.red/s/{isrc}.lrc"))?), "https://lrc.red".into(), None))
}

/// Better Lyrics (https://docs.betterlyrics.org): TTML Apple Music. Tanpa kunci hanya lagu yang sudah ada
/// di cache mereka yang dijawab; sisanya 401 dan dianggap tidak ditemukan.
fn better_lyrics(q: &Query) -> Option<Hit> {
    let ttml = text(&object(&format!("https://api.betterlyrics.org/getLyrics?{}", better_query(q)))?, "ttml")?;
    Some((parse_ttml(&ttml), "https://docs.betterlyrics.org".into(), None))
}

/// Lirik QQ Music lewat API Better Lyrics.
fn portato(q: &Query) -> Option<Hit> {
    let qrc = text(&object(&format!("https://api.betterlyrics.org/qq/getLyrics?{}", better_query(q)))?, "lyrics")?;
    Some((parse_qrc(&qrc), "https://docs.betterlyrics.org".into(), None))
}

/// Lirik KuGou lewat API Better Lyrics: LRC per baris.
fn kugou(q: &Query) -> Option<Hit> {
    let lrc = text(&object(&format!("https://api.betterlyrics.org/kugou/getLyrics?{}", better_query(q)))?, "lyrics")?;
    Some((parse_lrc(&lrc), "https://docs.betterlyrics.org".into(), None))
}

/// PaxSenix (https://lyrics.paxsenix.org/docs) butuh ID lagu Apple; ID itu dicari lewat iTunes Search,
/// API pencarian resmi Apple yang terbuka.
fn paxsenix(q: &Query) -> Option<Hit> {
    let search = object(&format!("https://itunes.apple.com/search?term={}&entity=song&limit=8", net::escape(&format!("{} {}", q.artist, q.title))))?;
    let id = objects(&array(&search, "results")?).into_iter().find_map(|song| {
        let near = (number(&song, "trackTimeMillis")? / 1000.0 - q.dur_s as f64).abs() <= NEAR_S;
        (near && same(&text(&song, "trackName")?, &q.title) && same(&text(&song, "artistName")?, &q.artist)).then(|| number(&song, "trackId")).flatten()
    })?;
    let found = object(&format!("https://lyrics.paxsenix.org/apple-music/lyrics?id={id:.0}"))?;
    // `content`: tiap baris berisi kata-kata berwaktu; `part` menandai suku kata yang menyambung ke berikutnya
    let by_word: Vec<Line> = array(&found, "content")
        .map(|rows| objects(&rows))
        .unwrap_or_default()
        .iter()
        .filter_map(|row| {
            let mut b = Builder::default();
            for word in objects(&array(row, "text")?) {
                let joined = word.GetNamedBoolean(&HSTRING::from("part")).unwrap_or(false);
                let piece = text(&word, "text")? + if joined { "" } else { " " };
                b.push(&piece, number(&word, "timestamp").zip(number(&word, "endtime")).map(|(s, e)| (s as i64, e as i64)));
            }
            Some(b.line(number(row, "timestamp")? as i64))
        })
        .collect();
    // lagu yang hanya berwaktu per baris tidak punya daftar kata; pakai LRC-nya
    let lines = if by_word.is_empty() { parse_lrc(&text(&found, "lrc")?) } else { tidy(by_word) };
    Some((lines, "https://lyrics.paxsenix.org".into(), None))
}

/// LyricsPlus (https://github.com/ibratabian17/LyricsPlus): agregator dengan beberapa server cermin.
fn lyrics_plus(q: &Query) -> Option<Hit> {
    const MIRRORS: [&str; 2] = ["lyricsplus.binimum.org", "lyricsplus.prjktla.my.id"];
    let query = format!("title={}&artist={}&album={}&duration={}", net::escape(&q.title), net::escape(&q.artist), net::escape(&q.album), q.dur_s);
    let found = MIRRORS.iter().find_map(|host| object(&format!("https://{host}/v2/lyrics/get?{query}")))?;
    // "None" berarti teks tanpa waktu
    if text(&found, "type")? == "None" {
        return None;
    }
    let lines = objects(&array(&found, "lyrics")?)
        .iter()
        .filter_map(|row| {
            let mut b = Builder::default();
            // `syllabus`: potongan kata berwaktu yang kalau disambung menjadi teks barisnya
            let parts = array(row, "syllabus").map(|a| objects(&a)).unwrap_or_default();
            for part in &parts {
                let timing = number(part, "time").zip(number(part, "duration")).map(|(t, d)| (t as i64, (t + d) as i64));
                b.push(&text(part, "text")?, timing);
            }
            if parts.is_empty() {
                b.push(&text(row, "text")?, None);
            }
            Some(b.line(number(row, "time")? as i64))
        })
        .collect();
    Some((tidy(lines), "https://github.com/ibratabian17/LyricsPlus".into(), None))
}

/// Unison (https://unison.betterlyrics.org): lirik urun daya. Lisensinya mewajibkan kredit ke Unison
/// (bertaut ke halaman lagunya) dan ke pengirim lirik.
fn unison(q: &Query) -> Option<Hit> {
    const BASE: &str = "https://unison.betterlyrics.org";
    let url = format!("{BASE}/lyrics?song={}&artist={}&album={}&duration={}", net::escape(&q.title), net::escape(&q.artist), net::escape(&q.album), q.dur_s);
    let data = object(&url)?.GetNamedObject(&HSTRING::from("data")).ok()?;
    let lyrics = text(&data, "lyrics")?;
    let lines = match text(&data, "format")?.as_str() {
        "ttml" => parse_ttml(&lyrics),
        "lrc" => parse_lrc(&lyrics),
        _ => return None,
    };
    let link = text(&data, "videoId").map_or(BASE.to_string(), |id| format!("{BASE}/song/{id}"));
    let by = data.GetNamedObject(&HSTRING::from("submitter")).ok().and_then(|s| Some((text(&s, "displayName")?, format!("{BASE}/curator/{}", text(&s, "keyId")?))));
    Some((lines, link, by))
}

/// Nilai teks sesudah `"key":"` pertama di `src`.
fn after<'a>(src: &'a str, key: &str) -> Option<&'a str> {
    src.split_once(&format!("\"{key}\":\"")).and_then(|(_, v)| v.split('"').next())
}

/// Larik JSON milik `key`, dipotong utuh dari jawaban yang besar supaya tidak perlu mengurai semuanya.
fn json_array<'a>(src: &'a str, key: &str) -> Option<&'a str> {
    let start = src.find(&format!("\"{key}\":["))? + key.len() + 3;
    let (mut depth, mut in_text, mut escaped) = (0i32, false, false);
    for (i, c) in src[start..].char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if in_text => escaped = true,
            '"' => in_text = !in_text,
            '[' | '{' if !in_text => depth += 1,
            ']' | '}' if !in_text => {
                depth -= 1;
                if depth == 0 {
                    return Some(&src[start..=start + i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// YouTube Music: lirik berwaktu per baris. Tidak ada API terbuka; yang dipakai adalah API internal
/// aplikasinya, dan lirik berwaktu hanya dijawab untuk klien aplikasi Android.
// shortcut: bergantung pada bentuk jawaban dan versi klien internal YouTube; kalau berubah, sumber ini
// diam-diam tidak menemukan apa pun dan sumber berikutnya yang dipakai.
fn youtube_music(q: &Query) -> Option<Hit> {
    const WEB: &str = r#""context":{"client":{"clientName":"WEB_REMIX","clientVersion":"1.20241106.01.00","hl":"en","gl":"US"}}"#;
    const APP: &str = r#""context":{"client":{"clientName":"ANDROID_MUSIC","clientVersion":"7.21.50","androidSdkVersion":30,"hl":"en","gl":"US"}}"#;
    const APP_AGENT: &str = "com.google.android.apps.youtube.music/7.21.50 (Linux; U; Android 11) gzip";
    let post = |path: &str, body: String, agent: &str| net::post_json(&format!("https://music.youtube.com/youtubei/v1/{path}?prettyPrint=false"), &body, agent, WAIT_MS * 2);
    // tanda kutip dan garis miring terbalik di judul harus aman di dalam JSON
    let term = format!("{} {}", q.artist, q.title).replace(['"', '\\'], " ");
    // 1. cari lagunya (saringan "Songs"), pilih hasil yang durasinya cocok
    let found = post("search", format!(r#"{{{WEB},"query":"{term}","params":"EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D"}}"#), "Mozilla/5.0")?;
    let id = found.split("musicResponsiveListItemRenderer").skip(1).find_map(|item| {
        let near = item.split("\"text\":\"").skip(1).filter_map(|t| t.split('"').next()).filter_map(|t| {
            let (m, s) = t.split_once(':')?;
            Some(m.parse::<i64>().ok()? * 60 + s.parse::<i64>().ok()?)
        });
        near.into_iter().any(|d| (d - q.dur_s).abs() as f64 <= NEAR_S).then(|| after(item, "videoId")).flatten()
    })?;
    // 2. halaman pemutar lagu itu memuat ID tab liriknya
    let watch = post("next", format!(r#"{{{WEB},"videoId":"{id}","isAudioOnly":true,"enablePersistentPlaylistPanel":true,"tunerSettingValue":"AUTOMIX_SETTING_NORMAL","playlistId":"RDAMVM{id}"}}"#), "Mozilla/5.0")?;
    let tab = watch.split("\"browseId\":\"").skip(1).filter_map(|t| t.split('"').next()).find(|t| t.starts_with("MPLY"))?;
    // 3. isi tab lirik: baris dengan waktu mulainya
    let page = post("browse", format!(r#"{{{APP},"browseId":"{tab}"}}"#), APP_AGENT)?;
    let rows = JsonArray::Parse(&HSTRING::from(json_array(&page, "timedLyricsData")?)).ok()?;
    let lines = objects(&rows)
        .iter()
        .filter_map(|row| {
            let at = text(&row.GetNamedObject(&HSTRING::from("cueRange")).ok()?, "startTimeMilliseconds")?.parse().ok()?;
            // baris berisi not musik saja menandai jeda instrumental
            let line = text(row, "lyricLine")?.trim_matches(|c: char| c == '\u{266A}' || c.is_whitespace()).to_string();
            Some(Line { at, text: line, words: Vec::new() })
        })
        .collect();
    Some((tidy(lines), format!("https://music.youtube.com/watch?v={id}"), None))
}

/// LRCLIB (https://lrclib.net/docs): cocokkan persis dulu, lalu pencarian bebas. Waktu per baris saja.
fn lrclib(q: &Query) -> Option<Hit> {
    const BASE: &str = "https://lrclib.net/api";
    let synced = |o: &JsonObject| text(o, "syncedLyrics").filter(|s| !s.trim().is_empty());
    let (t, a) = (net::escape(&q.title), net::escape(&q.artist));
    let found = object(&format!("{BASE}/get?track_name={t}&artist_name={a}&duration={}", q.dur_s)).and_then(|o| synced(&o)).or_else(|| {
        // judul ala YouTube "Artis - Lagu" tidak cocok dengan track_name, jadi pakai pencarian bebas
        let search = if q.title.contains(" - ") { format!("{BASE}/search?q={t}") } else { format!("{BASE}/search?track_name={t}&artist_name={a}") };
        let results = JsonArray::Parse(&HSTRING::from(http(&search)?)).ok()?;
        objects(&results)
            .iter()
            .filter_map(|o| Some(((number(o, "duration")? - q.dur_s as f64).abs(), synced(o)?)))
            // durasi beda jauh berarti versi lain, waktunya tidak akan pas
            .filter(|(diff, _)| *diff <= 5.0)
            .min_by(|x, y| x.0.total_cmp(&y.0))
            .map(|(_, lrc)| lrc)
    })?;
    Some((parse_lrc(&found), "https://lrclib.net".into(), None))
}

// ---------- posisi dan judul ----------

/// Indeks baris yang sedang dinyanyikan pada posisi `pos_ms`.
pub fn active(lines: &[Line], pos_ms: i64) -> Option<usize> {
    lines.partition_point(|l| l.at <= pos_ms).checked_sub(1)
}

/// Bagian baris yang sudah dinyanyikan pada `pos_ms`, sebagai jarak dari awal teks. `marks` berisi tiap
/// kata: (mulai, selesai, posisi akhir kata). Di dalam sebuah kata, jaraknya maju rata dari awal ke akhirnya.
pub fn sung(marks: &[(i64, i64, f32)], pos_ms: i64) -> f32 {
    let mut done = 0.0;
    for &(start, end, x) in marks {
        if pos_ms < start {
            break;
        }
        if pos_ms < end {
            return done + (x - done) * (pos_ms - start) as f32 / (end - start).max(1) as f32;
        }
        done = x;
    }
    done
}

/// Buang embel-embel judul ala YouTube: "(Official Video)", "[Lyrics]", "| Label".
pub fn clean_title(title: &str) -> String {
    const NOISE: [&str; 7] = ["official", "video", "audio", "lyric", "feat", "ft.", "visualizer"];
    let mut rest = title.split(" | ").next().unwrap_or(title);
    let mut out = String::new();
    while let Some(i) = rest.find(['(', '[']) {
        let close = if rest[i..].starts_with('(') { ')' } else { ']' };
        let Some(j) = rest[i..].find(close) else { break };
        let group = &rest[i..=i + j];
        out.push_str(&rest[..i]);
        if !NOISE.iter().any(|n| group.to_lowercase().contains(n)) {
            out.push_str(group);
        }
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn clean_artist(artist: &str) -> &str {
    artist.strip_suffix(" - Topic").unwrap_or(artist).trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Semua teks contoh di bawah ini karangan sendiri, bukan lirik lagu sungguhan.

    fn plain(at: i64, text: &str) -> Line {
        Line { at, text: text.into(), words: Vec::new() }
    }

    /// (waktu, teks) tiap baris, tanpa waktu per kata
    fn texts(lines: &[Line]) -> Vec<(i64, &str)> {
        lines.iter().map(|l| (l.at, l.text.as_str())).collect()
    }

    #[test]
    fn parses_lrc() {
        let l = parse_lrc("[ar:Someone]\n[00:12.50] Halo\n[01:02.345]Dunia\n[00:05.00][00:20.00] Reff\n[00:30.00]\nteks tanpa waktu");
        assert_eq!(l, vec![plain(5_000, "Reff"), plain(12_500, "Halo"), plain(20_000, "Reff"), plain(30_000, ""), plain(62_345, "Dunia")]);
    }

    #[test]
    fn enhanced_lrc_keeps_word_times() {
        let l = parse_lrc("[00:10.00]<00:10.00>satu <00:10.40>dua <00:10.90>tiga\n[00:12.00]a < b tetap\n[00:15.00]<00:15.00>ber<00:15.30>dua <00:15.80>");
        assert_eq!(texts(&l), vec![(10_000, "satu dua tiga"), (12_000, "a < b tetap"), (15_000, "berdua")]);
        // kata terakhir selesai saat baris berikutnya mulai
        assert_eq!(l[0].words, vec![(10_000, 10_400, 4), (10_400, 10_900, 8), (10_900, 12_000, 13)]);
        assert!(l[1].words.is_empty());
        // suku kata menyambung tanpa spasi; tag penutup memberi waktu selesai
        assert_eq!(l[2].words, vec![(15_000, 15_300, 3), (15_300, 15_800, 6)]);
    }

    #[test]
    fn parses_ttml() {
        let ttml = "<tt><head><metadata><text for=\"L1\">terjemahan, bukan baris</text></metadata></head>\
                    <body dur=\"1:40.000\"><div begin=\"5.000\"><p begin=\"5.250\" end=\"7.000\"><span begin=\"5.250\" end=\"5.600\">satu</span> <span begin=\"5.600\" end=\"5.900\">du</span><span begin=\"5.900\" end=\"6.500\">a</span></p>\n\
                    <p begin=\"1:02.500\" end=\"1:04\">Tom &amp; teman</p>\
                    <p>tanpa waktu</p><p begin=\"0:01:10.000\"><span begin=\"1:10.000\" end=\"1:11.000\">tiga <span ttm:role=\"x-bg\"><span begin=\"1:11.000\" end=\"1:12.000\">(latar)</span></span></span></p></div></body></tt>";
        let l = parse_ttml(ttml);
        assert_eq!(texts(&l), vec![(5_250, "satu dua"), (62_500, "Tom & teman"), (70_000, "tiga (latar)")]);
        assert_eq!(l[0].words, vec![(5_250, 5_600, 4), (5_600, 5_900, 7), (5_900, 6_500, 8)]);
        assert!(l[1].words.is_empty());
        assert_eq!(l[2].words, vec![(70_000, 71_000, 4), (71_000, 72_000, 12)]);
        assert_eq!(clock("63.4s"), Some(63_400));
        assert_eq!(clock("abc"), None);
    }

    #[test]
    fn parses_qrc_and_drops_credits() {
        let xml = "<?xml version=\"1.0\"?><QrcInfos><Lyric_1 LyricType=\"1\" LyricContent=\"[ti:Judul]\n[offset:0]\n\
                   [0,900]Judul(0,300) (300,100)-(400,100) (500,100)Artis(600,300)\n[900,800]Lyrics(900,300) by(1200,200)：(1400,100)Seseorang(1500,200)\n\
                   [5000,2000]satu(5000,400) (5400,100)dua(5500,400) (5900,100)(tiga)(6000,500)\n[8000,1000]it&apos;s(8000,500)\"/></QrcInfos>";
        let l = parse_qrc(xml);
        assert_eq!(texts(&l), vec![(5_000, "satu dua (tiga)"), (8_000, "it's")]);
        assert_eq!(l[0].words, vec![(5_000, 5_400, 4), (5_500, 5_900, 8), (6_000, 6_500, 15)]);
        assert!(parse_qrc("<x/>").is_empty());
    }

    #[test]
    fn karaoke_progress() {
        // tiga kata berakhir di 40, 90, dan 150 dari awal teks
        let marks = [(1_000, 1_400, 40.0), (1_500, 2_000, 90.0), (2_000, 3_000, 150.0)];
        assert_eq!(sung(&marks, 500), 0.0);
        assert_eq!(sung(&marks, 1_200), 20.0);
        // jeda antarkata: kata pertama tetap menyala penuh
        assert_eq!(sung(&marks, 1_450), 40.0);
        assert_eq!(sung(&marks, 1_750), 65.0);
        assert_eq!(sung(&marks, 2_500), 120.0);
        assert_eq!(sung(&marks, 9_000), 150.0);
        assert_eq!(sung(&[], 1_000), 0.0);
    }

    #[test]
    fn unescapes_xml() {
        assert_eq!(unescape("a &amp; b &#39;c&#x27; &lt;d&gt; &quot;e&quot; &tidakada; f & g"), "a & b 'c' <d> \"e\" &tidakada; f & g");
    }

    #[test]
    fn matches_names_loosely() {
        assert!(same("Lagu Baru", "lagu baru (Remastered 2011)"));
        assert!(same("Artis", "ARTIS & Tamu"));
        assert!(!same("Lagu Baru", "Lagu Lama"));
        assert!(!same("", "apa saja"));
    }

    #[test]
    fn every_source_has_a_unique_key() {
        let mut keys: Vec<_> = SOURCES.iter().map(|s| s.key).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), SOURCES.len());
    }

    #[test]
    fn finds_active_line() {
        let l = parse_lrc("[00:10.00]a\n[00:20.00]b");
        assert_eq!(active(&l, 9_999), None);
        assert_eq!(active(&l, 10_000), Some(0));
        assert_eq!(active(&l, 19_999), Some(0));
        assert_eq!(active(&l, 99_000), Some(1));
        assert_eq!(active(&[], 0), None);
    }

    #[test]
    fn cleans_titles() {
        assert_eq!(clean_title("Lagu (Official Music Video) [Lyrics]"), "Lagu");
        assert_eq!(clean_title("Lagu (Live at Wembley) (feat. X)"), "Lagu (Live at Wembley)");
        assert_eq!(clean_title("Artis - Lagu | Label Rekaman"), "Artis - Lagu");
        assert_eq!(clean_title("Lagu (belum ditutup"), "Lagu (belum ditutup");
        assert_eq!(clean_artist("Artis - Topic"), "Artis");
    }

    /// Butuh internet: `cargo test --release -- --ignored --nocapture live_sources`.
    /// Mencetak jumlah baris dan jenis waktu tiap sumber untuk satu lagu terkenal; teks liriknya tidak dicetak.
    #[test]
    #[ignore]
    fn live_sources() {
        let q = Query { title: "Yellow".into(), artist: "Coldplay".into(), album: "Parachutes".into(), dur_s: 269 };
        for s in &SOURCES {
            match (s.fetch)(&q) {
                Some((lines, link, by)) => {
                    let timed = lines.iter().filter(|l| !l.words.is_empty()).count();
                    // batas kata harus jatuh di dalam teks dan waktunya maju
                    let sane = lines.iter().all(|l| l.words.iter().all(|w| w.2 <= l.text.len() && l.text.is_char_boundary(w.2) && w.1 > w.0));
                    println!("{:<34} {} baris, {timed} berwaktu per kata (wajar: {sane}), kredit {link}{}", s.name, lines.len(), if by.is_some() { " + pengirim" } else { "" });
                }
                None => println!("{:<34} tidak ada", s.name),
            }
        }
    }
}

//! Accept or reject the cookie banner of a page: in the page itself, in iframes and in open or closed shadow roots.
//! Buttons are found by the ids of common consent tools, then by their words. No model is involved.
use anyhow::{Result, bail};
use rl_dom::{DOC, Document, NIL, NodeData, NodeId, state};
use rl_engine::{Page, PageView, layout_provider};
use serde_json::{Value, json};
use std::{collections::HashSet, time::{Duration, Instant}};

/// Buttons of consent tools: (accept, reject)
const TOOLS: &[(&str, &str)] = &[
    ("#onetrust-accept-btn-handler,#accept-recommended-btn-handler", "#onetrust-reject-all-handler,.ot-pc-refuse-all-handler"),
    ("#CybotCookiebotDialogBodyLevelButtonLevelOptinAllowAll,#CybotCookiebotDialogBodyButtonAccept", "#CybotCookiebotDialogBodyButtonDecline"),
    ("#didomi-notice-agree-button", "#didomi-notice-disagree-button"),
    ("#truste-consent-button", "#truste-consent-required"),
    ("[data-testid=uc-accept-all-button]", "[data-testid=uc-deny-all-button]"),
    (".cky-btn-accept", ".cky-btn-reject"), (".cmplz-accept", ".cmplz-deny"), (".osano-cm-accept-all", ".osano-cm-denyall"),
    (".cm-btn-accept-all", ".cm-btn-decline"), (".iubenda-cs-accept-btn", ".iubenda-cs-reject-btn"), (".fc-cta-consent", ".fc-cta-do-not-consent"),
    (".cmpboxbtnyes", ".cmpboxbtnno"), ("#axeptio_btn_acceptAll", "#axeptio_btn_dismiss"), ("#tarteaucitronPersonalize2", "#tarteaucitronAllDenied2"),
    (".cc-allow", ".cc-deny"),
];

// Beginnings of words, in English, German, French, Spanish, Italian, Portuguese, Dutch, Polish, Swedish, Danish, Norwegian, Finnish, Czech, Hungarian, Romanian and Greek, then
// Russian, Ukrainian, Bulgarian, Serbian, Croatian, Slovak, Slovenian, Catalan, Turkish, Vietnamese, Indonesian, Latvian, Lithuanian, Estonian, Arabic, Persian, Hebrew, Hindi, Thai, Japanese, Chinese and Korean.
const ACCEPT: &[&str] = &["accept", "allow", "agree", "akzept", "zustimm", "einverstanden", "erlaub", "zulassen", "autori", "acept", "aceit", "accett", "consent", "acconsent", "akkoord", "toestaan", "toestemm",
    "akcept", "zaakcept", "zgadzam", "zgoda", "zezw", "godkänn", "tillåt", "samtyck", "godkend", "tillad", "samtyk", "godta", "godkjenn", "tillat", "hyväksy", "salli", "přijm", "přijím", "souhlas", "povol", "elfogad", "αποδοχ", "αποδέχ", "αποδεχ", "συμφων",
    "принят", "приним", "соглас", "соглаш", "разреш", "прийня", "прийма", "погодж", "дозвол", "прием", "съглас", "прихв", "prihva", "slažem", "dopusti", "dozvoli", "prija", "súhlas", "sprejm", "strinja", "dovoli", "permet", "kabul", "onayl", "izin", "chấp", "đồng", "phép", "terima", "setuju", "izinkan", "piekrīt", "pieņem", "atļau", "sutink", "leisti", "priimti", "nõustu", "luba", "أوافق", "اوافق", "موافق", "أقبل", "اقبل", "قبول", "القبول", "السماح", "سماح", "أسمح", "اسمح", "پذیر", "אישור", "אשר", "קבל", "מאשר", "מסכימ", "מסכים", "स्वीकार", "सहमत", "अनुमति", "ยอมรับ", "อนุญาต", "ยินยอม", "同意", "受け入れ", "許可", "承諾", "承認", "接受", "允许", "允許", "수락", "허용", "동의"];
const REJECT: &[&str] = &["reject", "declin", "deny", "refus", "disagree", "ablehn", "verweiger", "rechaz", "deneg", "rifiut", "recus", "rejeit", "weiger", "afwijz", "odrzu", "odmaw", "odmów", "avvis", "avslå", "neka", "afvis", "hylkää", "kiellä", "kieltäy", "odmít", "zamít",
    "nesouhlas", "nepřij", "nepovol", "elutas", "resping", "refuz", "απόρριψ", "απορρίπτ", "απορριπτ",
    "отклон", "отказ", "отверг", "запрет", "відхил", "відмов", "отхвърл", "откаж", "одбиј", "odbij", "odbac", "odmiet", "zamiet", "nesúhlas", "zavrn", "rebutj", "denega", "reddet", "reddi", "chối", "tolak", "noraid", "nesutink", "atmes", "keeldu", "رفض", "الرفض", "أرفض", "ارفض", "נדח", "דחה", "דחיי", "דחיה", "סרב", "סירוב", "अस्वीक", "ปฏิเสธ", "拒否", "拒绝", "拒絕", "거부", "거절"];
const NEEDED: &[&str] = &["necess", "essential", "required", "notwend", "erforderlich", "essenz", "essenti", "nécess", "necesari", "necessár", "esencial", "essenci", "imprescind", "indispens", "noodzak", "niezbędn", "konieczn", "nödvänd", "nødvend", "välttämät", "pakolli", "nezbytn", "nutn", "szükség", "απαραίτητ",
    "необходим", "обязательн", "необхідн", "обов", "неопходн", "nužn", "neophodn", "potrebn", "nevyhnut", "nujn", "gerekli", "zorunlu", "thiết", "diperlukan", "nepieciešam", "būtin", "vajalik", "ضرور", "الضرور", "الأساسي", "اللازم", "المطلوب", "הכרחי", "חיוני", "נחוצ", "आवश्यक", "จำเป็น", "必要", "必須", "必需", "필수"];
/// Settings, a choice of the visitor, money and other things an accept button may be about
const ELSE: &[&str] = &["select", "auswahl", "ausgewählt", "sélection", "selecci", "selecc", "selezion", "seleç", "geselecteerd", "wybran", "valda", "valgte", "valitut", "vybran", "kiválaszt", "subscri", "abonn", "pay", "bezahl", "payer", "pagar", "kaufen",
    "invit", "notif", "withdraw", "widerruf", "terms", "offer",
    "выбран", "вибран", "избран", "odabran", "vybrat", "izbran", "seçil", "kasih", "المحدد", "الشروط", "الإشعارات", "דיוור", "चयनित", "ที่เลือก", "選択", "选择", "選擇", "所选", "所選", "通知", "招待", "邀请", "邀請", "購読", "订阅", "訂閱", "規約", "条款", "條款", "支払", "支付", "撤回", "について", "の同意", "선택", "알림", "초대", "구독", "약관", "결제", "철회"];
const SETTINGS: &[&str] = &["setting", "preference", "manage", "customi", "personali", "option", "choice", "purpose", "einstellung", "anpassen", "verwalten", "paramètr", "paramétr", "personnalis", "gérer", "préférence", "configur", "ajust", "preferen", "gestion", "gestisci", "gerir", "definiç", "instelling", "voorkeur", "beheer", "aanpassen",
    "ustawie", "dostosuj", "zarządzaj", "inställning", "anpassa", "hantera", "indstilling", "tilpas", "administrer", "innstilling", "asetuk", "muokkaa", "nastaven", "upravit", "beállítás", "testre", "setări", "ρυθμίσ",
    "настро", "параметр", "управл", "налашт", "керува", "подеш", "postavk", "podešav", "prilagod", "nastavitv", "ayar", "tercih", "yönet", "özelleştir", "cài", "tùy", "tuỳ", "pengaturan", "kelola", "iestatīj", "nustatym", "tvarky", "seaded", "إعداد", "الإعداد", "اعداد", "تخصيص", "إدارة", "خيارات", "تفضيل", "التفضيل", "تنظیم", "הגדר", "העדפ", "ניהול", "התאמ", "सेटिंग", "प्रबंध", "ตั้งค่า", "จัดการ", "設定", "设置", "管理", "カスタマイズ", "自定义", "自訂", "설정", "관리"];
const SAVE: &[&str] = &["save", "confirm", "speicher", "bestätig", "enregistr", "guardar", "salva", "conferma", "opslaan", "bevestig", "zapisz", "spara", "gem", "lagre", "tallenna", "uložit", "mentés", "αποθήκευσ",
    "сохран", "подтверд", "зберег", "підтверд", "запази", "spremi", "sačuvaj", "ulož", "shrani", "kaydet", "lưu", "simpan", "حفظ", "تأكيد", "שמור", "שמיר", "सहेज", "บันทึก", "保存", "儲存", "저장"];
// Whole words
const ALL: &[&str] = &["all", "alle", "alles", "allen", "tout", "tous", "toutes", "todo", "todos", "todas", "tudo", "tutti", "tutto", "wszystkie", "wszystko", "alla", "allt", "kaikki", "vše", "všechny", "összes", "mindet", "toate", "όλων", "όλα",
    "все", "всё", "всех", "всі", "усі", "всички", "све", "sve", "svi", "všetky", "všetko", "vse", "totes", "tots", "tümünü", "tümü", "tüm", "hepsini", "tất", "semua", "visas", "visus", "kõik", "kõigiga", "الكل", "كل", "جميع", "الجميع", "كافة", "همه", "הכל", "כל", "सभी", "ทั้งหมด", "すべて", "全て", "全部", "所有", "모두", "모든", "전체"];
const NOT: &[&str] = &["not", "don", "no", "nicht", "pas", "non", "não", "niet", "nie", "inte", "ikke", "nem", "nu", "δεν",
    "не", "verme", "etmiyorum", "không", "tidak", "لا", "عدم", "לא", "नहीं", "ไม่", "しない", "しません", "せず", "不", "않"];
const WITHOUT: &[&str] = &["without", "ohne", "sans", "sin", "senza", "sem", "zonder", "bez", "utan", "uden", "uten", "ilman", "nélkül", "fără", "χωρίς",
    "без", "nélküli", "olmadan", "tanpa", "بدون", "ללא"];
/// "Continue" and "consent" next to a word for "without"
const GO_ON: &[&str] = &["continu", "weiter", "fortfahr", "einwillig", "surf", "doorgaan", "verder", "kontynu", "przejd", "fortsæt", "fortsätt", "fortsett", "jatka", "pokrač", "folytat", "συνέχ",
    "продолж", "продовж", "nastav", "pokračov", "devam", "tiếp", "lanjut", "متابعة", "المتابعة", "המשך"];
const NOT_NEEDED: &[&str] = &["non essential", "nonessential", "non necessary", "nicht notwendig", "nicht essenz", "nicht erforderlich", "non nécess", "non essentiel", "no esencial", "non necessari", "não essencia",
    "非必要", "不必要", "не необходим", "غير الضروري"];
const ONLY: &[&str] = &["only", "just", "use", "nur", "seulement", "uniquement", "solo", "sólo", "solamente", "apenas", "só", "somente", "alleen", "enkel", "tylko", "endast", "bara", "kun", "bare", "vain", "pouze", "jen", "csak", "doar", "numai", "μόνο",
    "только", "лише", "тільки", "само", "samo", "iba", "len", "només", "yalnızca", "sadece", "chỉ", "hanya", "tikai", "tik", "ainult", "فقط", "רק", "בלבד", "केवल", "เท่านั้น", "เฉพาะ", "のみ", "だけ", "仅", "僅", "只", "만"];
// Whole labels
const FINE: &[&str] = &["ok", "okay", "ok got it", "got it", "i understand", "understood", "yes", "verstanden", "alles klar", "in ordnung", "ja", "ok verstanden", "j ai compris", "d accord", "ok d accord", "oui", "entendido", "de acuerdo", "sí", "ho capito", "va bene", "capito", "sì", "entendi", "concordo", "sim", "begrepen", "ik begrijp het",
    "rozumiem", "tak", "jag förstår", "jeg forstår", "forstået", "forstått", "selvä", "rozumím", "rendben", "értem", "de acord", "am înțeles", "εντάξει", "κατάλαβα",
    "хорошо", "ок", "понятно", "да", "я понимаю", "добре", "зрозуміло", "так", "разбирам", "razumijem", "razumem", "u redu", "v redu", "d acord", "tamam", "anladım", "evet", "oke", "mengerti", "ya", "حسنا", "حسنًا", "نعم", "فهمت", "הבנתי", "ठीक है", "ตกลง", "はい", "了解", "了解しました", "わかりました", "分かりました", "好", "好的", "知道了", "我知道了", "我明白了", "확인", "네", "알겠습니다"];
const NO_THANKS: &[&str] = &["no", "no thanks", "nein", "nein danke", "non merci", "no gracias", "no grazie", "não obrigado", "nee", "nee bedankt", "nie dziękuję", "nej tack", "nej tak", "nei takk", "ei kiitos", "ne děkuji", "nem köszönöm", "nu mulțumesc", "όχι",
    "нет", "нет спасибо", "ні", "ні дякую", "не благодаря", "ne hvala", "nie ďakujem", "no gràcies", "hayır", "hayır teşekkürler", "لا", "لا شكرا", "رد", "رد کردن", "رد همه", "رد کردن همه", "לא", "לא תודה", "いいえ", "不用了", "不 谢谢", "不 謝謝", "아니요", "아니오"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Act { Accept, Reject, Settings, Save }

/// Scripts of South and South-East Asia: some of their signs do not count as letters, but do not end a word either.
fn sign(c: char) -> bool { matches!(c, '\u{900}'..='\u{963}' | '\u{e00}'..='\u{e4e}') }
/// Is this written without spaces between the words (Thai, Japanese, Chinese) or with endings that hang on (Korean)? Then a word can stand anywhere in a text.
fn unspaced(s: &str) -> bool { s.starts_with(|c| matches!(c, '\u{e00}'..='\u{e7f}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}')) }
// The capital I with a dot becomes two signs in small letters
fn words(s: &str) -> Vec<String> { s.to_lowercase().replace('\u{307}', "").split(|c: char| !c.is_alphanumeric() && !sign(c)).filter(|w| !w.is_empty()).map(String::from).collect() }
/// What a button with this label does, and how sure that is (0 = best).
fn meaning(label: &str) -> Option<(Act, u8)> {
    let w = words(label);
    if w.is_empty() || w.len() > 9 || label.len() > 160 || label.chars().filter(|c| unspaced(c.encode_utf8(&mut [0; 4]))).count() > 30 { return None; }
    let starts = |l: &[&str]| w.iter().any(|w| l.iter().any(|s| w.starts_with(s) || unspaced(s) && w.contains(s)));
    let is = |l: &[&str]| w.iter().any(|w| l.iter().any(|s| w == s || unspaced(s) && w.contains(s)));
    let whole = w.join(" ");
    if FINE.contains(&whole.as_str()) { return Some((Act::Accept, 3)); }
    if NO_THANKS.contains(&whole.as_str()) { return Some((Act::Reject, 3)); }
    // "Cookie consent" is a headline, "I consent" is an answer
    let consent = w.iter().position(|w| w == "consent").is_some_and(|i| i > 0 && !matches!(w[i - 1].as_str(), "i" | "give" | "and" | "not"));
    let (yes, no) = (starts(ACCEPT) && !consent, starts(REJECT));
    let choice = starts(ELSE);
    if starts(SAVE) && !yes && !no { return Some((Act::Save, 1)); }
    if choice { return None; }
    if starts(SETTINGS) && !no { return (!yes).then_some((Act::Settings, 1)); }
    if no { return Some((Act::Reject, if is(ALL) { 0 } else { 1 })); }
    if is(WITHOUT) && (yes || starts(GO_ON)) { return Some((Act::Reject, 1)); }
    if any(&whole, NOT_NEEDED) { return yes.then_some((Act::Accept, 1)); }
    if yes && (is(NOT) || whole.contains("en hyväksy")) { return Some((Act::Reject, 1)); }
    if starts(NEEDED) { return (yes || is(ONLY)).then_some((Act::Reject, 2)); }
    yes.then(|| (Act::Accept, if is(ALL) { 0 } else { 1 }))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Button { frame: u32, node: NodeId, label: String }
/// What one look at the page found.
#[derive(Default)]
struct Seen { found: Vec<(Act, u8, Button)>, ticked: Vec<Button>, urls: Vec<(u32, String)> }
impl Seen {
    fn best(&self, act: Act, done: &HashSet<Button>) -> Option<&Button> { self.found.iter().filter(|f| f.0 == act && !done.contains(&f.2)).min_by_key(|f| f.1).map(|f| &f.2) }
    /// Settings links often stay on the page, so they do not count as a banner.
    fn banner(&self) -> bool { self.found.iter().any(|f| matches!(f.0, Act::Accept | Act::Reject)) }
}

const NAMES: &[&str] = &["cookie", "consent", "gdpr", "dsgvo", "rgpd", "cmp-", "-cmp", "cmpbox", "onetrust", "didomi", "truste", "usercentrics", "klaro", "osano", "iubenda", "termly", "axeptio", "tarteaucitron", "sp_message"];
const TOPIC: &[&str] = &["cookie", "gdpr", "dsgvo", "rgpd", "kakor", "informasjonskaps", "eväste", "süti", "ciastecz", "tracking technolog",
    "куки", "кукі", "бисквитк", "колачић", "kolačić", "piškotk", "galetes", "çerez", "slapuk", "sīkdat", "küpsis", "ملفات تعريف الارتباط", "كوكيز", "کوکی", "עוגיות", "कुकी", "คุกกี้", "クッキー", "쿠키"];
const PRIVACY: &[&str] = &["privacy", "datenschutz", "confidentialité", "vie privée", "privacidad", "privacidade", "prywatno", "integritet", "personvern", "yksityisyy", "soukromí", "personal data",
    "конфиденциальн", "конфіденційн", "الخصوصية", "gizlilik", "quyền riêng tư", "privasi", "פרטיות", "ความเป็นส่วนตัว", "プライバシー", "隐私", "隱私", "개인정보"];
fn any(text: &str, l: &[&str]) -> bool { l.iter().any(|w| text.contains(w)) }

struct Look<'a> { d: &'a Document, view: Option<&'a PageView<'a>>, /** box of an element; None without a layout engine */ rect: Option<&'a dyn Fn(NodeId) -> Option<[f32; 4]>>, /** the whole frame is about consent */ about: bool, child: bool }
/// Labels looked at closely in one frame
const MOST: usize = 200;
impl Look<'_> {
    fn up(&self, n: NodeId) -> NodeId { match self.d.node(n).data { NodeData::ShadowRoot { host, .. } => host, _ => self.d.node(n).parent } }
    /// Every node in document order, also inside shadow roots. A list instead of recursion: pages choose the depth.
    fn flat(&self, root: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let (d, mut todo) = (self.d, vec![root]);
        std::iter::from_fn(move || {
            let n = todo.pop()?;
            if matches!(d.tag(n), "script" | "style" | "template" | "noscript") { return Some(n); }
            let mut k = d.node(n).last;
            while k != NIL { todo.push(k); k = d.node(k).prev; }
            if let NodeData::Element { shadow, .. } = d.node(n).data { if shadow != NIL { todo.push(shadow); } }
            Some(n)
        })
    }
    fn style(&self, n: NodeId, prop: &str) -> Option<String> { self.view.and_then(|v| layout_provider()?.computed(v, n, prop)) }
    fn hidden(&self, n: NodeId) -> bool {
        if self.rect.is_some_and(|r| r(n).is_none_or(|r| r[2] < 2.0 || r[3] < 2.0)) || self.style(n, "visibility").is_some_and(|v| v != "visible") { return true; }
        let mut p = n;
        while p != NIL {
            if self.d.attr(p, "hidden").is_some() || self.d.attr(p, "style").is_some_and(|s| { let s: String = s.to_ascii_lowercase().split_whitespace().collect(); s.contains("display:none") || s.contains("visibility:hidden") }) { return true; }
            p = self.up(p);
        }
        false
    }
    fn text(&self, n: NodeId, max: usize) -> String {
        let mut s = String::new();
        for c in self.flat(n).take(5000) { if let NodeData::Text(t) = &self.d.node(c).data { s.push_str(t); s.push(' '); if s.len() > max { break; } } }
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }
    fn label(&self, n: NodeId) -> String {
        let d = self.d;
        let t = if d.tag(n) == "input" { String::new() } else { self.text(n, 400) };
        if !t.is_empty() { return t; }
        ["aria-label", "value", "title"].iter().find_map(|k| d.attr(n, k).filter(|v| !v.trim().is_empty())).unwrap_or("").trim().to_string()
    }
    /// Does this element belong to a cookie banner? A box around it has to name the topic, and be small or lie over the page.
    fn in_banner(&self, n: NodeId) -> bool {
        if self.about { return true; }
        let d = self.d;
        let (mut p, mut topic, mut over) = (n, false, false);
        for level in 0..40 {
            if p == NIL || d.tag(p) == "html" || (d.tag(p) == "body" && !self.child) { break; }
            if d.is_element(p) {
                let has = |k: &str| d.attr(p, k).unwrap_or("").to_ascii_lowercase();
                over |= matches!(has("role").as_str(), "dialog" | "alertdialog") || d.tag(p) == "dialog" || has("aria-modal") == "true" || self.style(p, "position").is_some_and(|v| v == "fixed" || v == "sticky");
                let t = if level < 15 { self.text(p, 8000).to_lowercase() } else { String::new() };
                // A footer link to the cookie rules does not turn the page around it into a banner.
                if !t.is_empty() && t.len() <= 8000 && !self.flat(p).take(5000).any(|c| matches!(d.tag(c), "footer" | "nav" | "main")) {
                    if any(&format!("{} {} {}", has("id"), has("class"), has("aria-label")), NAMES) || (t.len() <= 1500 && level > 0 && any(&t, TOPIC)) { return true; }
                    topic |= any(&t, TOPIC) || any(&t, PRIVACY);
                }
            }
            p = self.up(p);
        }
        topic && over
    }
    fn on(&self, n: NodeId) -> bool {
        let d = self.d;
        if d.attr(n, "disabled").is_some() || d.attr(n, "aria-disabled") == Some("true") { return false; }
        if d.tag(n) == "input" {
            let s = d.states.get(&n).copied().unwrap_or(0);
            return d.attr(n, "type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox")) && (s & state::CHECKED != 0 || (s & state::UNCHECKED == 0 && d.attr(n, "checked").is_some()));
        }
        matches!(d.attr(n, "role"), Some("switch" | "checkbox")) && d.attr(n, "aria-checked") == Some("true")
    }
    fn is_button(&self, n: NodeId) -> bool {
        let d = self.d;
        match d.tag(n) {
            "button" | "a" => true, "" => false,
            "input" => d.attr(n, "type").is_some_and(|t| matches!(t.to_ascii_lowercase().as_str(), "button" | "submit")),
            _ => matches!(d.attr(n, "role"), Some("button" | "link")) || d.attr(n, "onclick").is_some() || d.attr(n, "tabindex").is_some_and(|t| !t.starts_with('-'))
                || d.attr(n, "class").is_some_and(|c| { let c = c.to_ascii_lowercase(); c.contains("btn") || c.contains("button") }),
        }
    }
    fn buttons(&self) -> (Vec<(Act, u8, NodeId, String)>, Vec<(NodeId, String)>) {
        let (d, all, mut left) = (self.d, self.flat(DOC).collect::<Vec<_>>(), MOST);
        let (mut out, mut ticked): (Vec<(Act, u8, NodeId, String)>, _) = (vec![], vec![]);
        for root in all.iter().copied().filter(|&n| n == DOC || matches!(d.node(n).data, NodeData::ShadowRoot { .. })) {
            for (yes, no) in TOOLS { for (act, css) in [(Act::Accept, yes), (Act::Reject, no)] {
                for n in d.query_all(root, css).unwrap_or_default() { if !self.hidden(n) { out.push((act, 0, n, self.label(n))); } }
            } }
        }
        for n in all {
            if self.is_button(n) {
                if out.iter().any(|o| o.2 == n) { continue; }
                let label = self.label(n);
                if let Some((act, rank)) = meaning(&label).filter(|_| left > 0) { left -= 1; if !self.hidden(n) && self.in_banner(n) { out.push((act, rank + 1, n, label)); } }
            }
            if left > 0 && self.on(n) { left -= 1; if self.in_banner(n) { ticked.push((n, String::new())); } }
        }
        (out, ticked)
    }
}

/// Buttons of one frame, and its iframes: (element, shown, about consent)
type FrameLook = (Vec<(Act, u8, NodeId, String)>, Vec<(NodeId, String)>, Vec<(NodeId, bool, bool)>);
fn look_at(v: &mut PageView, about: bool, child: bool) -> FrameLook {
    let v: &PageView = v;
    let rects = layout_provider().map(|l| l.rects(v));
    let rect = |n: NodeId| rects.as_ref().and_then(|r| r.get(&n).copied());
    let l = Look { d: v.doc, view: Some(v), rect: rects.is_some().then_some(&rect as _), about, child };
    let (buttons, ticked) = l.buttons();
    let frames = l.flat(DOC).filter(|&n| matches!(v.doc.tag(n), "iframe" | "frame")).map(|n| {
        let names = ["id", "class", "name", "title", "src"].iter().map(|k| v.doc.attr(n, k).unwrap_or("")).collect::<Vec<_>>().join(" ").to_ascii_lowercase();
        (n, !l.hidden(n), any(&names, NAMES) || names.contains("privacy-mgmt"))
    }).collect();
    (buttons, ticked, frames)
}
async fn look(page: &Page) -> Result<Seen> {
    let mut seen = Seen::default();
    // (parent frame, iframe element, about consent) of the frames that are shown
    let mut shown: Vec<(u32, NodeId, bool)> = vec![];
    for f in page.frames().await? {
        let about = match (f.parent, f.node) { (Some(p), Some(n)) => match shown.iter().find(|s| s.0 == p && s.1 == n) { Some(s) => s.2, None => continue }, _ => false };
        // A frame can go away while the others are read
        let Ok((buttons, ticked, frames)) = page.with_frame_view(f.id, move |v| look_at(v, about, f.parent.is_some())).await else { continue };
        shown.extend(frames.into_iter().filter(|x| x.1).map(|x| (f.id, x.0, about || x.2)));
        let button = |node, label| Button { frame: f.id, node, label };
        seen.found.extend(buttons.into_iter().map(|(a, r, n, l)| (a, r, button(n, l))));
        seen.ticked.extend(ticked.into_iter().map(|(n, l)| button(n, l)));
        if f.id != 0 { seen.urls.push((f.id, f.url)); }
    }
    Ok(seen)
}
/// Look again and again until `ok` or the time is up.
async fn look_until(page: &Page, time: Duration, ok: impl Fn(&Seen) -> bool) -> Result<Seen> {
    let end = Instant::now() + time;
    loop {
        let s = look(page).await?;
        if ok(&s) || Instant::now() >= end { return Ok(s); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Press the button that accepts or rejects cookies; a confirmation, or the way through the settings, is followed.
/// Returns {"clicked": [{"label", "frame"?}], "gone": bool}. No banner with such a button is an error.
pub async fn cookie_banner(page: &Page, accept: bool) -> Result<Value> {
    let want = if accept { Act::Accept } else { Act::Reject };
    let (mut done, mut clicked) = (HashSet::new(), vec![]);
    // Consent tools often start after the page
    let usable = |s: &Seen| s.best(want, &HashSet::new()).is_some() || (!accept && s.banner() && s.best(Act::Settings, &HashSet::new()).is_some());
    let mut s = look_until(page, Duration::from_millis(1000), usable).await?;
    if !s.banner() { bail!("no cookie banner was found on this page"); }
    let mut gone = false;
    for _ in 0..5 {
        let (b, last) = match (s.best(want, &done), s.best(Act::Settings, &done), s.best(Act::Save, &done)) {
            (Some(b), ..) => (b.clone(), true),
            (None, Some(b), _) if !accept && clicked.is_empty() => (b.clone(), false),
            (None, _, Some(b)) if !accept && !clicked.is_empty() => {
                let b = b.clone();
                for t in &s.ticked { page.click_in(t.frame, t.node).await?; }
                if !look_until(page, Duration::from_millis(500), |s| s.ticked.is_empty()).await?.ticked.is_empty() { bail!("the settings of the cookie banner are open, but not everything could be switched off; nothing was saved"); }
                (b, true)
            }
            _ => break,
        };
        page.click_in(b.frame, b.node).await?;
        let mut c = json!({ "label": b.label.chars().take(100).collect::<String>() });
        if let Some((_, u)) = s.urls.iter().find(|u| u.0 == b.frame) { c["frame"] = u.as_str().into(); }
        clicked.push(c);
        done.insert(b);
        s = if last { look_until(page, Duration::from_millis(1500), |s| !s.banner() || s.best(want, &done).is_some()).await? }
            else { look_until(page, Duration::from_millis(2000), |s| s.best(want, &done).is_some() || s.best(Act::Save, &done).is_some()).await? };
        if last && !s.banner() {
            // Some pages put it back at once: only a banner that stays away is gone
            let quiet = Instant::now() + Duration::from_millis(400);
            while Instant::now() < quiet && !s.banner() && page.busy().await? { tokio::time::sleep(Duration::from_millis(60)).await; s = look_until(page, Duration::ZERO, |_| true).await?; }
            if !s.banner() { s = look(page).await?; }
            gone = !s.banner(); if gone { break; }
        }
    }
    if clicked.is_empty() { bail!("the cookie banner has no button to {} cookies", if accept { "accept" } else { "reject" }); }
    if !gone && s.banner() && !accept && clicked.len() == 1 && done.iter().all(|b| matches!(meaning(&b.label), Some((Act::Settings, _)))) { bail!("the settings of the cookie banner are open, but no button to reject cookies was found there"); }
    Ok(json!({ "clicked": clicked, "gone": gone }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn act(s: &str) -> Option<Act> { meaning(s).map(|m| m.0) }
    #[test]
    fn labels_have_a_meaning() {
        for s in ["Accept all", "I agree", "Yes, I accept all cookies", "Allow all", "OK", "Got it!", "Alle akzeptieren", "J'accepte", "Tout accepter & fermer", "Accepteren en sluiten", "Godta alle", "Souhlasím", "I consent", "Accept non-essential cookies", "AGREE AND CLOSE"] { assert_eq!(act(s), Some(Act::Accept), "{s}"); }
        for s in ["Reject all", "Do not accept", "Don't allow", "Only necessary", "Accept only essential cookies", "Use necessary cookies only", "Nur technisch notwendige Cookies", "Nicht zustimmen", "Ohne Einwilligung fortfahren", "Continuer sans accepter", "No acepto", "Nie zgadzam się", "Niet akkoord", "Nesouhlasím", "En hyväksy", "No, thanks", "I do not consent", "Decline optional", "Reject non-essential cookies"] { assert_eq!(act(s), Some(Act::Reject), "{s}"); }
        for s in ["Manage preferences", "Cookie settings", "Einstellungen", "Gérer mes choix", "Personalizza"] { assert_eq!(act(s), Some(Act::Settings), "{s}"); }
        for s in ["Save", "Confirm my choices", "Auswahl speichern", "Save settings"] { assert_eq!(act(s), Some(Act::Save), "{s}"); }
        for s in ["", "Search", "Learn more", "About us", "Accept invitation", "Reject and subscribe", "Accept selected", "Allow notifications", "Cookie consent", "Withdraw consent", "Necessary cookies", "Close", "Sign in", "Accept the terms", "Accept or pay", "Not now", "Shop without account",
            "By pressing this button you accept that we and our partners use cookies"] { assert_eq!(act(s), None, "{s}"); }
    }
    #[test]
    fn labels_of_more_languages() {
        // accept all, reject, only what is needed, settings
        for l in [["Принять все", "Отклонить все", "Только необходимые", "Настройки"], ["Прийняти всі", "Відхилити", "Лише необхідні", "Налаштування"], ["Приемам всички", "Отхвърлям", "Само необходимите", "Настройки"], ["Prihvati sve", "Odbij sve", "Samo nužni kolačići", "Postavke"],
            ["Prijať všetko", "Odmietnuť", "Iba nevyhnutné", "Nastavenia"], ["Sprejmi vse", "Zavrni", "Samo nujni", "Nastavitve"], ["Acceptar totes", "Rebutjar", "Només necessàries", "Configurar"], ["TÜMÜNÜ KABUL ET", "Reddet", "Yalnızca gerekli çerezler", "Ayarlar"],
            ["Chấp nhận tất cả", "Từ chối", "Chỉ cookie cần thiết", "Cài đặt"], ["Terima semua", "Tolak semua", "Hanya yang diperlukan", "Pengaturan"], ["قبول الكل", "رفض الكل", "الضرورية فقط", "إعدادات ملفات تعريف الارتباط"], ["قبول همه", "رد کردن همه", "فقط ضروری", "تنظیمات"],
            ["קבל הכל", "דחה הכל", "הכרחיות בלבד", "הגדרות"], ["सभी स्वीकार करें", "सभी अस्वीकार करें", "केवल आवश्यक", "सेटिंग्स"], ["ยอมรับทั้งหมด", "ปฏิเสธทั้งหมด", "เฉพาะที่จำเป็น", "ตั้งค่าคุกกี้"], ["すべて受け入れる", "すべて拒否する", "必要なCookieのみ許可", "Cookieの設定"],
            ["全部接受", "全部拒绝", "仅限必要", "Cookie 设置"], ["接受所有 Cookie", "拒絕", "只允許必要的 Cookie", "管理偏好"], ["모두 허용", "모두 거부", "필수 쿠키만 허용", "쿠키 설정"]] {
            assert_eq!([act(l[0]), act(l[1]), act(l[2]), act(l[3])], [Some(Act::Accept), Some(Act::Reject), Some(Act::Reject), Some(Act::Settings)], "{l:?}");
        }
        for s in ["同意する", "同意して続ける", "はい", "同意", "أوافق", "Согласен", "İzin ver", "동의합니다", "ตกลง", "אני מסכים"] { assert_eq!(act(s), Some(Act::Accept), "{s}"); }
        for s in ["同意しない", "同意せずに続ける", "不同意", "لا أوافق", "Не согласен", "İzin verme", "동의하지 않음", "ไม่ยอมรับ", "Không đồng ý", "Продолжить без принятия"] { assert_eq!(act(s), Some(Act::Reject), "{s}"); }
        for s in ["検索", "通知を許可", "利用規約に同意", "選択したものを許可", "同意を撤回", "Cookieの同意について", "订阅", "Terima kasih", "이용약관 동의", "بحث", "Поиск", "このボタンを押すと、当社とパートナーがクッキーを使用することに同意したものとみなされます"] { assert_eq!(act(s), None, "{s}"); }
    }
    #[test]
    fn all_comes_before_some() { assert!(meaning("Accept all").unwrap().1 < meaning("Accept").unwrap().1 && meaning("Reject").unwrap().1 < meaning("Only necessary").unwrap().1); }
    fn find(html: &str) -> Vec<(Act, String)> {
        let d = rl_dom::parse_document(html, false);
        Look { d: &d, view: None, rect: None, about: false, child: false }.buttons().0.into_iter().map(|b| (b.0, b.3)).collect()
    }
    #[test]
    fn only_buttons_of_a_banner_count() {
        assert_eq!(find("<div><p>We use cookies.</p><div><button>Accept</button></div></div>"), [(Act::Accept, "Accept".into())]);
        assert_eq!(find("<div id=app><p>Join the team</p><button>Accept</button><footer>Cookie policy</footer></div>"), []);
        assert_eq!(find("<div role=dialog><p>We value your privacy</p><button>Agree</button></div>"), [(Act::Accept, "Agree".into())]);
        assert_eq!(find("<div><p>We value your privacy</p><button>Agree</button></div>"), []);
        assert_eq!(find("<div class=cookie-bar style='display: none'><button>Accept</button></div>"), []);
        let long = "word ".repeat(1000);
        assert_eq!(find(&format!("<div><p>cookies {long}</p><button>Accept</button></div>")), []);
        assert_eq!(find(&format!("<div role=dialog><p>cookies {long}</p><button>Accept</button></div>")).len(), 1);
    }
    #[test]
    fn deep_pages_are_fine() { find(&format!("{}<button>Accept</button>", "<div>".repeat(20_000))); }
}

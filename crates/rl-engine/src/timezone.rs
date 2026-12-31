//! Time zone and locale of one context or page. V8 has a single default for each per process, so pages that want
//! something else get the functions of `js/28-timezone.js`; the rules of their zone come from the ICU inside V8, so the
//! answers are the same as V8's own.
use crate::identity;
use anyhow::{Result, ensure};
use std::{ffi::{CString, c_char, c_void}, ptr::NonNull};

/// What a context or page wants; None = what lies below it (context, browser, process).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub timezone: Option<String>, pub locale: Option<String>,
    /// Languages as in Accept-Language, when they are not to follow the locale.
    pub languages: Option<String>,
}
impl Place {
    pub fn new(timezone: Option<&str>, locale: Option<&str>) -> Result<Self> { Ok(Place { timezone: timezone.map(check).transpose()?, locale: locale.map(check_locale).transpose()?, languages: None }) }
    /// The fields of `self`, and those of `below` where it has none. A locale also decides the languages.
    pub fn over(&self, below: &Place) -> Place {
        Place { timezone: self.timezone.clone().or_else(|| below.timezone.clone()), locale: self.locale.clone().or_else(|| below.locale.clone()), languages: self.languages.clone().or_else(|| if self.locale.is_some() { None } else { below.languages.clone() }) }
    }
    pub fn accept_language(&self) -> Option<String> {
        match (&self.languages, &self.locale) { (Some(l), _) if l.contains(';') => Some(l.clone()), (Some(l), _) => Some(identity::accept_language(&names(l))), (None, Some(l)) => Some(identity::accept_language(&identity::languages(l))), _ => None }
    }
    /// navigator.languages
    pub fn language_list(&self) -> Option<Vec<String>> { match (&self.languages, &self.locale) { (Some(l), _) => Some(names(l)), (None, Some(l)) => Some(identity::languages(l)), _ => None } }
}
/// "de-DE,de;q=0.9" -> de-DE, de
fn names(l: &str) -> Vec<String> { l.split(',').filter_map(|x| x.split(';').next()).map(str::trim).filter(|x| !x.is_empty() && *x != "*").map(String::from).collect() }

pub fn check_locale(l: &str) -> Result<String> { identity::canonical_locale(l).map_err(|_| anyhow::anyhow!("Invalid locale name: {l}")) }
/// Only names from the time zone database: Intl takes no others.
pub fn check(name: &str) -> Result<String> {
    crate::init_v8(); // makes the data of ICU available
    let id: Vec<u16> = name.encode_utf16().collect(); let (mut out, mut known, mut e) = ([0u16; 128], 0i8, 0i32);
    if (1..100).contains(&id.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_+-".contains(&b)) { unsafe { ucal_getCanonicalTimeZoneID_78(id.as_ptr(), id.len() as i32, out.as_mut_ptr(), 128, &mut known, &mut e); } }
    ensure!(known != 0 && e <= 0 && name != "Etc/Unknown", "Invalid timezone ID: {name}");
    Ok(name.into())
}

// C interface of the ICU that is linked into V8. The number is its major version: a V8 with a newer one does not link
// until it is changed here.
unsafe extern "C" {
    fn ucal_open_78(zone: *const u16, len: i32, locale: *const c_char, kind: i32, e: *mut i32) -> *mut c_void;
    fn ucal_close_78(cal: *mut c_void);
    fn ucal_setMillis_78(cal: *mut c_void, t: f64, e: *mut i32);
    fn ucal_get_78(cal: *const c_void, field: i32, e: *mut i32) -> i32;
    fn ucal_getTimeZoneOffsetFromLocal_78(cal: *const c_void, skipped: i32, repeated: i32, raw: *mut i32, dst: *mut i32, e: *mut i32);
    fn ucal_getTimeZoneDisplayName_78(cal: *const c_void, kind: i32, locale: *const c_char, out: *mut u16, cap: i32, e: *mut i32) -> i32;
    fn ucal_getCanonicalTimeZoneID_78(id: *const u16, len: i32, out: *mut u16, cap: i32, known: *mut i8, e: *mut i32) -> i32;
}
const ZONE_OFFSET: i32 = 15; const DST_OFFSET: i32 = 16;
const FORMER: i32 = 4; // skipped and repeated times count with the offset before the change, as ECMAScript wants
const EN_US: *const c_char = c"en_US".as_ptr();

/// V8 asks for summer or standard time outside of 1970 to 2038 at the same day of a year from 2008 to 2035 that starts
/// on the same weekday and is a leap year or not as well.
fn name_time(t: f64) -> f64 {
    const DAY: i64 = 86_400_000;
    if !t.is_finite() || (0.0..=i32::MAX as f64 * 1000.0).contains(&t) { return t }
    let t = t as i64; let (days, rest) = (t.div_euclid(DAY), t.rem_euclid(DAY));
    let first = |y: i64| 365 * (y - 1970) + (y - 1).div_euclid(4) - (y - 1).div_euclid(100) + (y - 1).div_euclid(400) - 477; // day number of 1 January
    let mut y = 1970 + days.div_euclid(366); while first(y + 1) <= days { y += 1 } while first(y) > days { y -= 1 }
    // calendars repeat every 28 years here; of the years that fit V8 takes this one
    let (weekday, leap) = ((first(y) + 4).rem_euclid(7), first(y + 1) - first(y) == 366);
    let like = 2008 + (if leap { 1956 } else { 1967 } + weekday * 12 % 28 + 84 - 2008) % 28;
    ((first(like) + days - first(y)) * DAY + rest) as f64
}

/// The rules of one zone. Not shared between threads.
pub struct Zone { cal: NonNull<c_void>, long: [Option<String>; 2], lang: String }
impl Zone {
    pub fn open(name: &str) -> Option<Zone> {
        crate::init_v8();
        let id: Vec<u16> = name.encode_utf16().collect(); let mut e = 0;
        let cal = NonNull::new(unsafe { ucal_open_78(id.as_ptr(), id.len() as i32, EN_US, 0, &mut e) })?;
        let z = Zone { cal, long: [None, None], lang: String::new() }; (e <= 0).then_some(z)
    }
    /// (whole offset from UTC, daylight saving part of it) in milliseconds, at a time in UTC or at a local time.
    pub fn offset(&self, t: f64, local: bool) -> (i32, i32) {
        if !t.is_finite() { return (0, 0) }
        let (c, mut e, mut raw, mut dst) = (self.cal.as_ptr(), 0, 0, 0);
        unsafe {
            ucal_setMillis_78(c, t, &mut e);
            if local { ucal_getTimeZoneOffsetFromLocal_78(c, FORMER, FORMER, &mut raw, &mut dst, &mut e) } else { raw = ucal_get_78(c, ZONE_OFFSET, &mut e); dst = ucal_get_78(c, DST_OFFSET, &mut e) }
        }
        if e > 0 { (0, 0) } else { (raw + dst, dst) }
    }
    /// Long name in the language `locale` at a time in UTC, as in Date.prototype.toString.
    pub fn long_name(&mut self, t: f64, locale: &str) -> &str {
        let summer = self.offset(name_time(t), false).1 != 0; let c = self.cal.as_ptr();
        if self.lang != locale { self.lang = locale.into(); self.long = [None, None] }
        let l = CString::new(locale).unwrap_or_default();
        self.long[summer as usize].get_or_insert_with(|| { let (mut b, mut e) = ([0u16; 256], 0); let n = unsafe { ucal_getTimeZoneDisplayName_78(c, if summer { 2 } else { 0 }, l.as_ptr(), b.as_mut_ptr(), 256, &mut e) }; if e > 0 { String::new() } else { String::from_utf16_lossy(&b[..n.clamp(0, 256) as usize]) } })
    }
}
impl Drop for Zone { fn drop(&mut self) { unsafe { ucal_close_78(self.cal.as_ptr()) } } }

#[cfg(test)]
mod tests {
    use super::*;
    const H: i32 = 3_600_000;
    #[test] fn offsets_follow_daylight_saving() {
        let z = Zone::open("America/New_York").unwrap();
        assert_eq!((z.offset(1710053999999.0, false), z.offset(1710054000000.0, false)), ((-5 * H, 0), (-4 * H, H)));
        // 02:30 on 10 March 2024 does not exist, 01:30 on 3 November comes twice: the offset before the change counts
        assert_eq!((z.offset(1710037800000.0, true).0, z.offset(1730597400000.0, true).0), (-5 * H, -4 * H));
        assert_eq!(z.offset(f64::NAN, false), (0, 0));
    }
    #[test] fn long_names() { let mut z = Zone::open("Europe/Paris").unwrap(); 
        assert_eq!((z.long_name(0.0, "en-US").to_string(), z.long_name(1.72e12, "en-US").to_string(), z.long_name(1.72e12, "de-DE").to_string()), ("Central European Standard Time".into(), "Central European Summer Time".into(), "Mitteleuropäische Sommerzeit".into()));
        assert_eq!(z.long_name(-3e12, "en-US"), "Central European Standard Time"); }
    #[test] fn years_that_stand_for_others() { assert_eq!((name_time(5.0), name_time(-1.0), name_time(f64::MIN_POSITIVE)), (5.0, 1956527999999.0, f64::MIN_POSITIVE)) }
    #[test] fn only_real_zones() { for z in ["Europe/Berlin", "UTC", "Asia/Kolkata", "US/Pacific"] { assert_eq!(check(z).unwrap(), z) } for z in ["", "Mars/Base", "GMT+05:00", "Etc/Unknown", "Europe/Berlin\0"] { assert!(check(z).is_err(), "{z:?}") } }
    #[test] fn a_page_goes_before_its_context() {
        let ctx = Place::new(Some("Asia/Tokyo"), Some("ja-jp")).unwrap(); let page = Place { locale: Some("de-DE".into()), ..Default::default() };
        assert_eq!(page.over(&ctx), Place::new(Some("Asia/Tokyo"), Some("de_DE")).unwrap());
        assert_eq!(page.accept_language().unwrap(), "de-DE,de;q=0.9,en-US;q=0.8,en;q=0.7");
        let said = Place { languages: Some("nl-NL, nl;q=0.5".into()), ..page.clone() }; assert_eq!((said.accept_language().unwrap(), said.language_list().unwrap()), ("nl-NL, nl;q=0.5".into(), vec!["nl-NL".to_string(), "nl".into()]));
        assert_eq!(page.over(&said).languages, None); assert_eq!(Place::default().over(&said).languages, said.languages);
        assert_eq!(Place { languages: Some("fr,en".into()), ..Default::default() }.accept_language().unwrap(), "fr,en;q=0.9"); assert_eq!(Place::default().accept_language(), None);
    }
}

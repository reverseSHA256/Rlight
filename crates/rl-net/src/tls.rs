//! Key exchange groups for TLS connections.
use rustls::{NamedGroup, crypto::{CryptoProvider, SupportedKxGroup, aws_lc_rs::{ALL_KX_GROUPS, default_provider}}};

/// Names people use, first the one shown in messages.
const NAMES: &[(NamedGroup, &[&str])] = &[
    (NamedGroup::X25519MLKEM768, &["X25519MLKEM768"]), (NamedGroup::X25519, &["X25519"]),
    (NamedGroup::secp256r1, &["P-256", "secp256r1", "prime256v1"]), (NamedGroup::secp384r1, &["P-384", "secp384r1"]),
    (NamedGroup::secp256r1MLKEM768, &["SecP256r1MLKEM768"]), (NamedGroup::secp384r1MLKEM1024, &["SecP384r1MLKEM1024"]),
    (NamedGroup::MLKEM768, &["MLKEM768"]), (NamedGroup::MLKEM1024, &["MLKEM1024"]),
];

/// The groups for these names, in the given order.
fn groups(names: &[String]) -> anyhow::Result<Vec<&'static dyn SupportedKxGroup>> {
    let mut out: Vec<&'static dyn SupportedKxGroup> = vec![];
    for n in names {
        let group = NAMES.iter().find(|(_, l)| l.iter().any(|x| x.eq_ignore_ascii_case(n.trim()))).and_then(|(g, _)| ALL_KX_GROUPS.iter().find(|k| k.name() == *g));
        let Some(group) = group else { anyhow::bail!("key exchange group \"{n}\" is not supported; choose from {}", NAMES.iter().map(|(_, l)| l[0]).collect::<Vec<_>>().join(", ")) };
        anyhow::ensure!(!out.iter().any(|o| o.name() == group.name()), "key exchange group \"{n}\" is given twice");
        out.push(*group);
    }
    Ok(out)
}

/// Every TLS connection made after this offers only these groups. The TLS library keeps this setting per process, so it can be chosen once.
pub(crate) fn use_groups(names: &[String]) -> anyhow::Result<()> {
    if names.is_empty() { return Ok(()) }
    let kx_groups = groups(names)?;
    let list = |g: &[&'static dyn SupportedKxGroup]| g.iter().map(|g| g.name()).collect::<Vec<_>>();
    let want = list(&kx_groups);
    let _ = CryptoProvider { kx_groups, ..default_provider() }.install_default(); // fails when there is one already
    anyhow::ensure!(CryptoProvider::get_default().is_some_and(|p| list(&p.kx_groups) == want), "other key exchange groups are already in use in this process");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::NamedGroup;
    fn names(s: &[&str]) -> Result<Vec<NamedGroup>, String> {
        groups(&s.iter().map(|s| s.to_string()).collect::<Vec<_>>()).map(|g| g.iter().map(|g| g.name()).collect()).map_err(|e| e.to_string())
    }
    #[test]
    fn groups_keep_their_order_and_know_other_names() {
        assert_eq!(names(&["P-384", "x25519", "prime256v1", "X25519MLKEM768"]).unwrap(), [NamedGroup::secp384r1, NamedGroup::X25519, NamedGroup::secp256r1, NamedGroup::X25519MLKEM768]);
    }
    #[test]
    fn unknown_empty_and_repeated_groups_are_errors() {
        let e = names(&["X25519", "P-999"]).unwrap_err();
        assert!(e.contains("\"P-999\"") && e.contains("X25519MLKEM768") && e.contains("P-256"), "{e}");
        assert!(names(&[""]).is_err() && names(&["P-256", "secp256r1"]).unwrap_err().contains("twice"));
    }
}

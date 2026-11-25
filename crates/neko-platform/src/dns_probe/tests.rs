// Tests extracted from `crates/neko-platform/src/dns_probe.rs` (lines 657-906) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

/// Build a response with a controlled header, one answer and one authority record.
fn response(id: u16, flags: u16, answers: &[(&str, u16, Vec<u8>)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&id.to_be_bytes());
    bytes.extend_from_slice(&flags.to_be_bytes());
    bytes.extend_from_slice(&1_u16.to_be_bytes());
    bytes.extend_from_slice(&u16::try_from(answers.len()).expect("count").to_be_bytes());
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    encode_name(&mut bytes, "www.youtube.com").expect("name");
    bytes.extend_from_slice(&TYPE_A.to_be_bytes());
    bytes.extend_from_slice(&CLASS_IN.to_be_bytes());
    for (name, rtype, rdata) in answers {
        encode_name(&mut bytes, name).expect("name");
        bytes.extend_from_slice(&rtype.to_be_bytes());
        bytes.extend_from_slice(&CLASS_IN.to_be_bytes());
        bytes.extend_from_slice(&60_u32.to_be_bytes());
        bytes.extend_from_slice(
            &u16::try_from(rdata.len())
                .expect("rdata length")
                .to_be_bytes(),
        );
        bytes.extend_from_slice(rdata);
    }
    bytes
}

#[test]
fn a_query_encodes_the_name_the_type_and_the_class() {
    let query = build_query(0x1234, "www.youtube.com", TYPE_A).expect("query");
    assert_eq!(&query[..2], &[0x12, 0x34]);
    assert_eq!(query[2], 0x01, "RD must be set");
    assert_eq!(&query[4..6], &[0x00, 0x01], "one question");
    assert_eq!(query[12], 3, "the first label is `www`");
    assert_eq!(&query[13..16], b"www");
    assert_eq!(&query[query.len() - 4..query.len() - 2], &[0x00, 0x01]);
}

#[test]
fn a_query_refuses_an_impossible_name() {
    assert!(build_query(1, "", TYPE_A).is_err());
    assert!(build_query(1, "a..b", TYPE_A).is_err());
    assert!(build_query(1, &"a".repeat(64), TYPE_A).is_err());
}

#[test]
fn a_positive_answer_parses_its_address_and_flags() {
    let bytes = response(
        7,
        0x8180,
        &[("www.youtube.com", TYPE_A, vec![142, 250, 1, 1])],
    );
    let answer = parse_response(&bytes).expect("parse");
    assert_eq!(answer.id, 7);
    assert!(answer.is_noerror());
    assert!(!answer.authoritative);
    assert_eq!(
        answer.addresses(),
        vec![IpAddr::V4(Ipv4Addr::new(142, 250, 1, 1))]
    );
    assert_eq!(judge_positive(&answer), CanaryVerdict::Ok);
}

#[test]
fn nxdomain_with_the_authoritative_flag_is_the_forgery_signature() {
    // The exact shape the August-2026 wiki describes: `NXDOMAIN`, `aa` set, empty AUTHORITY.
    let bytes = response(9, 0x8583, &[]);
    let answer = parse_response(&bytes).expect("parse");
    assert!(answer.is_nxdomain());
    assert!(answer.authoritative);
    assert!(answer.authority.is_empty());
    assert_eq!(
        judge_positive(&answer),
        CanaryVerdict::NxdomainAuthoritative
    );
}

#[test]
fn an_aaaa_only_substitution_is_caught_by_asking_aaaa() {
    // One provider forged only `AAAA`; a canary that asked only `A` would have seen success.
    let bytes = response(11, 0x8180, &[("www.youtube.com", TYPE_AAAA, vec![0; 16])]);
    let answer = parse_response(&bytes).expect("parse");
    assert_eq!(answer.addresses(), vec![IpAddr::V6(Ipv6Addr::UNSPECIFIED)]);
    assert_eq!(judge_positive(&answer), CanaryVerdict::Unusable);
}

#[test]
fn a_sinkhole_in_a_private_range_is_not_usable() {
    let bytes = response(
        13,
        0x8180,
        &[("www.youtube.com", TYPE_A, vec![10, 0, 0, 1])],
    );
    let answer = parse_response(&bytes).expect("parse");
    assert_eq!(judge_positive(&answer), CanaryVerdict::Unusable);
}

#[test]
fn the_negative_control_wants_an_honest_negative_answer() {
    let with_soa = response(15, 0x8183, &[]);
    // Re-parse a crafted response whose AUTHORITY is non-empty by building it directly.
    let mut answer = parse_response(&with_soa).expect("parse");
    answer.authority.push(DnsRecord {
        name: "invalid".to_owned(),
        rtype: 6,
        rdata: vec![0; 4],
    });
    assert_eq!(judge_negative(&answer), CanaryVerdict::Ok);

    let empty = parse_response(&with_soa).expect("parse");
    assert_eq!(judge_negative(&empty), CanaryVerdict::Unusable);

    // `NOERROR` **with addresses** for a name that cannot exist is a resolver inventing answers.
    let invented = parse_response(&response(17, 0x8180, &[])).expect("parse");
    assert_eq!(judge_negative(&invented), CanaryVerdict::Unusable);
    let mut invented = invented;
    invented.answers.push(DnsRecord {
        name: "nekotui-canary-check.example.com".to_owned(),
        rtype: TYPE_A,
        rdata: vec![93, 184, 216, 34],
    });
    assert_eq!(judge_negative(&invented), CanaryVerdict::Unusable);
}

/// The shape `example.com` actually returns for a name that does not exist: an empty `NOERROR`
/// with a SOA. Measured against our resolver, `1.1.1.1` and `8.8.8.8` — all three agree, so a
/// control that accepted only `NXDOMAIN` could never pass (ADR-0073).
#[test]
fn an_empty_noerror_with_a_soa_is_an_honest_negative_answer() {
    let mut answer = parse_response(&response(21, 0x8180, &[])).expect("parse");
    assert!(answer.is_noerror());
    assert!(answer.addresses().is_empty());
    assert_eq!(judge_negative(&answer), CanaryVerdict::Unusable);
    answer.authority.push(DnsRecord {
        name: "example.com".to_owned(),
        rtype: 6,
        rdata: vec![0; 4],
    });
    assert_eq!(judge_negative(&answer), CanaryVerdict::Ok);
}

/// `discord.com` has `A` records and no `AAAA` records at all. A resolver that says so is working.
#[test]
fn a_name_with_no_records_of_this_type_is_an_answer_and_not_a_failure() {
    let mut answer = parse_response(&response(23, 0x8180, &[])).expect("parse");
    answer.authority.push(DnsRecord {
        name: "discord.com".to_owned(),
        rtype: 6,
        rdata: vec![0; 4],
    });
    assert_eq!(judge_positive(&answer), CanaryVerdict::NoData);
    assert!(answer.addresses().is_empty());

    // The weaker claim, and the one a forgery probe needs: honest, but not "usable".
    let verdict = judge_positive(&answer);
    assert!(verdict.is_honest());
    assert!(!verdict.is_ok());
}

/// The line between "the zone says there is nothing" and "the resolver said nothing".
#[test]
fn an_empty_noerror_without_a_soa_is_still_unusable() {
    let answer = parse_response(&response(25, 0x8180, &[])).expect("parse");
    assert!(answer.authority.is_empty());
    assert_eq!(judge_positive(&answer), CanaryVerdict::Unusable);
}

#[test]
fn a_truncated_udp_response_is_reported_rather_than_guessed() {
    let bytes = response(19, 0x8380, &[("www.youtube.com", TYPE_A, vec![1, 2, 3, 4])]);
    let answer = parse_response(&bytes).expect("parse");
    assert!(answer.truncated);

    // A response cut inside a record must refuse, not return a partial answer.
    let cut = &bytes[..bytes.len() - 3];
    assert!(parse_response(cut).is_err());
}

#[test]
fn a_short_packet_is_refused() {
    assert!(parse_response(&[]).is_err());
    assert!(parse_response(&[0, 1, 2]).is_err());
}

#[test]
fn a_compression_loop_is_refused() {
    // A name at offset 12 that points at itself.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&1_u16.to_be_bytes());
    bytes.extend_from_slice(&0x8180_u16.to_be_bytes());
    bytes.extend_from_slice(&1_u16.to_be_bytes());
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&[0xC0, 0x0C]); // pointer to offset 12 == itself
    bytes.extend_from_slice(&TYPE_A.to_be_bytes());
    bytes.extend_from_slice(&CLASS_IN.to_be_bytes());
    assert!(parse_response(&bytes).is_err());
}

#[test]
fn bogons_are_recognised_on_both_families() {
    for address in [
        "0.0.0.0",
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.1.1",
        "100.64.0.1",
        "198.18.0.1",
        "203.0.113.9",
        "224.0.0.1",
        "255.255.255.255",
        "::1",
        "fe80::1",
        "fd00::1",
    ] {
        assert!(
            is_bogon(address.parse().expect("addr")),
            "{address} must be a bogon"
        );
    }
    for address in ["1.1.1.1", "142.250.1.1", "2606:4700:4700::1111"] {
        assert!(
            !is_bogon(address.parse().expect("addr")),
            "{address} must be usable"
        );
    }
}

#[test]
fn a_timeout_is_its_own_verdict() {
    // Bind a socket nobody answers on: a closed port gives ICMP unreachable on some systems and a
    // timeout on others, so the assertion is that the verdict is *not* Ok, not which failure it is.
    let server = "127.0.0.1:1".parse().expect("addr");
    let outcome = probe(
        server,
        "www.youtube.com",
        RecordType::A,
        Duration::from_millis(150),
        true,
    );
    assert!(!outcome.verdict.is_ok());
}

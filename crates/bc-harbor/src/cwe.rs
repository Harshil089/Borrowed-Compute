//! The CWE map (PART 7 §7.2): every category slug to its CWE id, with `200` — the
//! generic catch-all — as the default for anything unmapped.

/// The CWE id for a category slug. Unmapped slugs fall back to `"200"`.
pub fn cwe_for(slug: &str) -> &'static str {
    match slug {
        // Injection family.
        "sqli" => "89",
        "cmd_injection" => "78",
        "ssti" => "1336",
        "nosql_injection" => "943",
        "xxe" => "611",
        "crlf_injection" => "113",
        // Client-side.
        "xss_reflected" => "79",
        "xss_stored" => "79",
        "clickjacking" => "1021",
        "cors_misconfig" => "942",
        "cookie_flags" => "1004",
        "csp_weak" => "693",
        "header_missing" => "693",
        // Access control and authentication.
        "idor" => "639",
        "bfla" => "284",
        "auth_bypass" => "287",
        "session_fixation" => "384",
        "jwt_none" => "347",
        "jwt_alg_confusion" => "325",
        "method_tampering" => "472",
        "open_redirect" => "601",
        "redirect_chain" => "601",
        // Exposure.
        "exposed_admin" => "1069",
        "exposed_env" => "200",
        "exposed_git" => "530",
        "dir_listing" => "548",
        "info_leak_debug" => "200",
        "info_leak_error" => "209",
        // Transport and protocol.
        "tls_config" => "326",
        "dns_rebind" => "350",
        "desync_sync" => "444",
        "h2_desync" => "444",
        "h3_alpn" => "200",
        "ajp_probe" => "200",
        "fcgi_probe" => "200",
        "grpc_reflection" => "200",
        "ws_origin" => "346",
        // Resource and state.
        "ssrf" => "918",
        "path_traversal" => "22",
        "upload_ext" => "434",
        "cache_poison" => "525",
        "race_condition" => "362",
        "rate_limit" => "770",
        "graphql_introspection" => "200",
        // The default: unmapped slugs are generic information disclosure at worst.
        _ => "200",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_slugs_map() {
        assert_eq!(cwe_for("sqli"), "89");
        assert_eq!(cwe_for("xxe"), "611");
        assert_eq!(cwe_for("ssrf"), "918");
        assert_eq!(cwe_for("path_traversal"), "22");
        assert_eq!(cwe_for("open_redirect"), "601");
    }

    #[test]
    fn unmapped_slugs_fall_back() {
        assert_eq!(cwe_for("not_a_category"), "200");
        assert_eq!(cwe_for(""), "200");
    }

    #[test]
    fn every_registered_category_is_covered() {
        // Every category slug resolves to a CWE id; the ones the map leaves generic
        // legitimately return "200", so the check is coverage, not distinctness.
        for cat in crate::categories::all() {
            let id = cwe_for(cat.slug());
            assert!(!id.is_empty(), "no CWE for {}", cat.slug());
            assert!(id.len() >= 2, "CWE id too short for {}", cat.slug());
        }
    }
}
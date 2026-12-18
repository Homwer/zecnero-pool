//! Tests for the configuration file.

use super::*;

/// The example configuration shipped with the bridge.
const EXAMPLE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/zecnero-bridge.toml"));

#[test]
fn the_generated_config_is_the_example_file_and_the_defaults() {
    assert_eq!(GENERATED_CONFIG, EXAMPLE);
    assert_eq!(
        toml::from_str::<Config>(GENERATED_CONFIG).unwrap(),
        Config::default()
    );
}

#[test]
fn an_empty_file_is_the_default_configuration() {
    assert_eq!(toml::from_str::<Config>("").unwrap(), Config::default());
}

#[test]
fn the_example_file_is_the_default_configuration() {
    // Every value in the example is commented as the default, so the two must
    // not drift apart.
    assert_eq!(
        toml::from_str::<Config>(EXAMPLE).unwrap(),
        Config::default()
    );
}

#[test]
fn the_defaults_are_the_testnet_ones() {
    let config = Config::default();

    // Specification section 5.13: Testnet RPC is 18732.
    assert_eq!(config.node.rpc_url, "http://127.0.0.1:18732");
    assert_eq!(config.stratum.listen_addr.to_string(), "127.0.0.1:3333");
    assert!(config.mining.long_poll);
    assert_eq!(config.stratum.share_difficulty, None);
}

#[test]
fn the_network_is_unset_by_default_and_read_from_the_file() {
    // Unset means the node's own network; set, it is a check on the node.
    assert_eq!(NodeConfig::default().network, None);

    let config: Config = toml::from_str(
        r#"
        [node]
        network = "Regtest"
        "#,
    )
    .unwrap();

    assert_eq!(config.node.network, Some(Network::Regtest));
}

#[test]
fn a_top_level_network_is_accepted_and_ignored() {
    // The tester's file: `network` at the top, as in zecnerod.toml.
    let config: Config = toml::from_str(
        r#"
        network = "Testnet"

        [node]
        rpc_url = "http://127.0.0.1:18732"
        "#,
    )
    .unwrap();

    assert!(config.network.is_some());
    assert_eq!(config.node, NodeConfig::default());

    // Any value is accepted, since none is used.
    assert!(toml::from_str::<Config>("network = 3").is_ok());
}

#[test]
fn an_unknown_network_is_refused() {
    let error = toml::from_str::<Config>(
        r#"
        [node]
        network = "Zcash"
        "#,
    )
    .unwrap_err();

    assert!(error.to_string().contains("Zcash"), "{error}");
}

#[test]
fn the_generated_config_names_every_field() {
    // `generate` promises every field. A field added to the configuration
    // without a line in the generated file would be undiscoverable, which is
    // how the schema was found last time: with `strings` on the binary.
    let mut defaults = toml::Value::try_from(Config::default()).unwrap();
    let optional = [
        ("node", "network"),
        ("node", "cookie_path"),
        ("node", "rpc_user"),
        ("node", "rpc_password"),
        ("stratum", "share_difficulty"),
        ("pool", "fee_address"),
    ];

    for (section, key) in optional {
        defaults[section]
            .as_table_mut()
            .unwrap()
            .insert(key.to_string(), toml::Value::Boolean(true));
    }

    for (section, fields) in defaults.as_table().unwrap() {
        assert!(
            GENERATED_CONFIG.contains(&format!("\n[{section}]\n")),
            "[{section}] is missing"
        );

        for key in fields.as_table().unwrap().keys() {
            assert!(
                GENERATED_CONFIG.contains(&format!("\n{key} = "))
                    || GENERATED_CONFIG.contains(&format!("\n# {key} = ")),
                "{section}.{key} is missing from the generated config",
            );
        }
    }
}

#[test]
fn every_generated_line_is_explained() {
    // Every setting, commented out or not, sits under a comment that says what
    // it does.
    let lines: Vec<&str> = GENERATED_CONFIG.lines().collect();

    for (index, line) in lines.iter().enumerate() {
        let setting = line.strip_prefix("# ").unwrap_or(line);
        let is_setting = setting.split_once(" = ").is_some_and(|(key, _)| {
            !key.is_empty() && key.chars().all(|c| c.is_ascii_lowercase() || c == '_')
        });

        if is_setting {
            assert!(
                index > 0 && lines[index - 1].starts_with('#'),
                "line {} ({line}) has no explanation above it",
                index + 1,
            );
        }
    }
}

#[test]
fn the_default_cookie_is_zecnerod_s_default() {
    // `zecnerod` writes `<dirs::cache_dir()>/zebra/.cookie` on every network.
    let path = default_cookie_path().expect("a test machine has a cache directory");

    assert!(path.ends_with("zebra/.cookie"), "{}", path.display());
    assert_eq!(
        path.parent().unwrap().parent(),
        dirs::cache_dir().as_deref()
    );
}

#[test]
fn a_parse_error_is_one_line_naming_the_file_and_line() {
    let error = Config::parse(
        Path::new("bridge.toml"),
        "[node]\nrpc_url = \"http://127.0.0.1:18732\"\n\n[node]\ntimeout_secs = 5\n",
    )
    .unwrap_err()
    .to_string();

    assert!(!error.contains('\n'), "{error}");
    assert!(error.contains("bridge.toml at line 4"), "{error}");
    assert!(error.contains("zecnero-bridge generate"), "{error}");
}

#[test]
fn a_missing_default_file_gives_the_defaults() {
    let (config, found) =
        Config::load_or_default(Path::new("/nonexistent/zecnero-bridge.toml")).unwrap();

    assert!(!found);
    assert_eq!(config, Config::default());
}

#[test]
fn a_partial_file_keeps_the_other_defaults() {
    let config: Config = toml::from_str(
        r#"
        [stratum]
        listen_addr = "0.0.0.0:4444"
        share_difficulty = 5000
        "#,
    )
    .unwrap();

    assert_eq!(config.stratum.listen_addr.to_string(), "0.0.0.0:4444");
    assert_eq!(config.stratum.share_difficulty, Some(5000));
    assert_eq!(config.node, NodeConfig::default());
    assert_eq!(config.mining, MiningConfig::default());
}

#[test]
fn a_misspelled_key_is_refused() {
    // A silently ignored `rpc_ur` would leave the bridge pointed at the
    // default node, which is worse than failing to start.
    let error = toml::from_str::<Config>(
        r#"
        [node]
        rpc_ur = "http://127.0.0.1:8732"
        "#,
    )
    .unwrap_err();

    assert!(error.to_string().contains("rpc_ur"), "{error}");
}

#[test]
fn a_missing_file_says_which_one() {
    let error = Config::load(Path::new("/nonexistent/zecnero-bridge.toml")).unwrap_err();

    assert!(
        error
            .to_string()
            .contains("/nonexistent/zecnero-bridge.toml"),
        "{error}"
    );
}

#[test]
fn each_connection_gets_an_equal_part_of_keep_jobs_and_at_least_two() {
    let limits = |keep_jobs, max_connections| {
        StratumConfig {
            keep_jobs,
            max_connections,
            ..StratumConfig::default()
        }
        .job_limits()
    };

    assert_eq!(StratumConfig::default().job_limits(), (64, 2));
    assert_eq!(limits(100, 32), (100, 3));

    // keep_jobs must be larger than max_connections. Not larger, as in every
    // file `generate` wrote before 0.1.2, or too small for two jobs each: it
    // is raised to two per connection.
    assert_eq!(limits(32, 32), (64, 2));
    assert_eq!(limits(33, 32), (64, 2));
    assert_eq!(limits(8, 1), (8, 8));
}

#[test]
fn the_pool_is_off_by_default_with_the_planned_values() {
    let pool = PoolConfig::default();

    assert!(!pool.enabled);
    assert_eq!(pool.fee_address, None);
    assert_eq!(pool.fee_ppm, 10_000);
    assert_eq!(pool.min_payout, 100_000);
    assert_eq!(pool.max_outputs, 200);
    assert_eq!(pool.window_factor_percent, 200);
    assert_eq!(pool.refresh_secs, 30);
    assert_eq!(pool.api_listen.to_string(), "127.0.0.1:8091");
    assert_eq!(pool.start_difficulty, 20_000);
    assert_eq!(pool.min_difficulty, 5_000);
    assert_eq!(pool.target_share_secs, 15);
    assert_eq!(pool.validate(None), Ok(()));
}

/// A configuration file with an enabled pool paying `fee_address`, and
/// `extra` lines under `[pool]`.
fn pool_file(network: Option<&str>, fee_address: &str, extra: &str) -> String {
    let node = network
        .map(|network| format!("[node]\nnetwork = \"{network}\"\n\n"))
        .unwrap_or_default();

    format!("{node}[pool]\nenabled = true\nfee_address = \"{fee_address}\"\n{extra}\n")
}

#[test]
fn an_enabled_pool_with_a_valid_fee_address_loads() {
    let mainnet = crate::pool::test_address(Network::Mainnet, 7);
    let config =
        Config::parse(Path::new("pool.toml"), &pool_file(None, &mainnet, "fee_ppm = 5000")).unwrap();

    assert!(config.pool.enabled);
    assert_eq!(config.pool.fee_address.as_deref(), Some(mainnet.as_str()));
    assert_eq!(config.pool.fee_ppm, 5000);
    assert_eq!(config.pool.max_outputs, 200);

    // With the network named, the address must be of that network.
    assert!(Config::parse(
        Path::new("pool.toml"),
        &pool_file(Some("Mainnet"), &mainnet, "")
    )
    .is_ok());

    let error = Config::parse(
        Path::new("pool.toml"),
        &pool_file(Some("Testnet"), &mainnet, ""),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("pool.fee_address"), "{error}");
    assert!(error.contains("of Testnet"), "{error}");
    assert!(!error.contains('\n'), "{error}");
}

#[test]
fn an_enabled_pool_needs_a_fee_address() {
    let error = Config::parse(Path::new("pool.toml"), "[pool]\nenabled = true\n")
        .unwrap_err()
        .to_string();

    assert!(error.contains("pool.fee_address is required"), "{error}");
    assert!(error.contains("pool.toml"), "{error}");
}

#[test]
fn pool_values_out_of_range_are_refused() {
    let address = crate::pool::test_address(Network::Testnet, 3);
    let refused = |extra: &str, key: &str| {
        let error = Config::parse(Path::new("pool.toml"), &pool_file(None, &address, extra))
            .unwrap_err()
            .to_string();
        assert!(error.contains(key), "{extra}: {error}");
    };

    refused("fee_ppm = 100001", "pool.fee_ppm");
    refused("max_outputs = 0", "pool.max_outputs");
    refused("max_outputs = 1001", "pool.max_outputs");
    refused("min_payout = 9223372036854775808", "pool.min_payout");
    refused("window_factor_percent = 0", "pool.window_factor_percent");
    refused("refresh_secs = 0", "pool.refresh_secs");
    refused("target_share_secs = 0", "pool.target_share_secs");
    refused("min_difficulty = 0", "pool.min_difficulty");
    refused(
        "start_difficulty = 100\nmin_difficulty = 200",
        "pool.start_difficulty",
    );
    refused("fee_address_typo = 1", "fee_address_typo");

    // The limits themselves are allowed.
    for extra in ["fee_ppm = 100000", "max_outputs = 1", "max_outputs = 1000"] {
        assert!(
            Config::parse(Path::new("pool.toml"), &pool_file(None, &address, extra)).is_ok(),
            "{extra}"
        );
    }
}

#[test]
fn a_bad_fee_address_is_refused_even_with_the_pool_off() {
    let error = Config::parse(
        Path::new("pool.toml"),
        "[pool]\nfee_address = \"nu1notatransparentaddress\"\n",
    )
    .unwrap_err()
    .to_string();

    assert!(error.contains("pool.fee_address"), "{error}");
}

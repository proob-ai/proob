//! The client's plumbing without a server: the token never prints, the
//! budget counts every attempt, repository ids parse from the forms GitHub
//! and git give, and an unreachable API is a transport error, not a panic.
use proob_effects::error::ApiError;
use proob_effects::github::{CallBudget, GITHUB, GitHubApi, GitHubClient, Origin, RepoId, Token, server};

#[test]
fn the_token_is_never_printed() {
    let token = Token::new("  ghp_secretvalue123  ").expect("non-empty");
    assert_eq!(format!("{token:?}"), "Token([redacted])");
    assert_eq!(token.to_string(), "[redacted]");
    assert!(!format!("{token:?}{token}").contains("secret"));
    assert!(Token::new("   ").is_none());
}

#[test]
fn the_budget_counts_down_and_refuses_when_spent() {
    let budget = CallBudget::new(2);
    assert!(budget.spend().is_ok());
    assert!(budget.spend().is_ok());
    assert_eq!(budget.spend(), Err(ApiError::RateLimited));
    assert_eq!((budget.remaining(), budget.spent()), (0, 2));
}

#[test]
fn repository_ids_parse() {
    let want = RepoId { owner: "proob-ai".into(), name: "proob".into() };
    assert_eq!(RepoId::parse("proob-ai/proob"), Some(want.clone()));
    assert_eq!(RepoId::parse("proob-ai/proob.git"), Some(want));
    assert_eq!(RepoId::parse("proob"), None);
    assert_eq!(RepoId::parse("a/b/c"), None);
}

/// `Origin::of`, where ssh knows the two aliases a user with two accounts has.
fn origin(url: &str, server: &str) -> Origin {
    Origin::of(url, server, |alias| match alias {
        "work-alias" => Some("GitHub.com".into()),
        "over-443" => Some("ssh.github.com".into()),
        "other" => Some("git.example.com".into()),
        _ => None,
    })
}

fn elsewhere(host: &str) -> Origin {
    Origin::Elsewhere { host: host.into() }
}

#[test]
fn an_origin_on_github_names_its_repository() {
    let want = Origin::GitHub(RepoId { owner: "acme".into(), name: "widgets".into() });
    for url in [
        "https://github.com/acme/widgets.git",
        "https://github.com/acme/widgets/",
        "https://someone:secret@github.com/acme/widgets",
        "https://GitHub.COM/acme/widgets",
        "git@github.com:acme/widgets.git",
        "git@GITHUB.com:/acme/widgets.git",
        "github.com:acme/widgets",
        "ssh://git@github.com/acme/widgets",
        "ssh://git@ssh.github.com:443/acme/widgets.git",
        "git@work-alias:acme/widgets.git",
        "ssh://git@work-alias/acme/widgets.git",
        "git@over-443:acme/widgets.git",
    ] {
        assert_eq!(origin(url, GITHUB), want, "{url}");
    }
}

#[test]
fn an_origin_on_another_server_is_never_githubs() {
    for (url, host) in [
        ("https://git.example.com/acme/widgets.git", "git.example.com"),
        ("git@git.example.com:acme/widgets.git", "git.example.com"),
        ("ssh://git@git.example.com:2222/acme/widgets.git", "git.example.com"),
        ("https://github.com.example.org/acme/widgets", "github.com.example.org"),
        ("git@github.com.example.org:acme/widgets", "github.com.example.org"),
        ("https://notgithub.com/acme/widgets", "notgithub.com"),
        ("https://github.com@evil.example/acme/widgets", "evil.example"),
        ("https://github.com:x@evil.example/acme/widgets", "evil.example"),
        ("https://evil.example?@github.com/acme/widgets", "evil.example"),
        ("https://evil.example#@github.com/acme/widgets", "evil.example"),
        ("ssh://github.com@evil.example/acme/widgets", "evil.example"),
        ("github.com@evil.example:acme/widgets", "evil.example"),
        ("https://evil.example/github.com/acme", "evil.example"),
        ("git@other:acme/widgets.git", "git.example.com"),
        ("git@Unknown-Alias:acme/widgets.git", "unknown-alias"),
        // Only ssh has aliases.
        ("https://work-alias/acme/widgets.git", "work-alias"),
    ] {
        assert_eq!(origin(url, GITHUB), elsewhere(host), "{url}");
    }
}

#[test]
fn an_origin_that_names_no_server_or_no_repository_is_nowhere() {
    for url in [
        "nonsense",
        "/srv/git/widgets.git",
        "../acme:widgets/x",
        "file:///acme/widgets",
        "file://github.com/acme/widgets",
        "https://github.com/acme",
        "git@github.com:acme/widgets/more",
    ] {
        assert_eq!(origin(url, GITHUB), Origin::Nowhere, "{url}");
    }
}

/// Nothing that ssh could read as an option, or a shell in the user's ssh
/// config as a command, is handed to it.
#[test]
fn ssh_is_asked_about_plain_host_names_only() {
    for url in ["-oProxyCommand=x:acme/widgets", "git@$(x):acme/widgets", "git@a;b:acme/widgets"] {
        let asked = Origin::of(url, GITHUB, |alias| panic!("asked ssh about {alias}"));
        assert!(matches!(asked, Origin::Elsewhere { .. }), "{url}: {asked:?}");
    }
}

#[test]
fn an_enterprise_server_is_the_only_one_asked_when_it_is_set() {
    for (api, host) in [
        ("https://api.github.com", GITHUB),
        ("https://ghe.example.com/api/v3", "ghe.example.com"),
        ("https://api.acme.ghe.com", "acme.ghe.com"),
        ("http://127.0.0.1:8080", "127.0.0.1"),
    ] {
        assert_eq!(server(api), host, "{api}");
    }
    let id = RepoId { owner: "acme".into(), name: "widgets".into() };
    assert_eq!(origin("git@ghe.example.com:acme/widgets.git", "ghe.example.com"), Origin::GitHub(id));
    assert_eq!(origin("git@github.com:acme/widgets.git", "ghe.example.com"), elsewhere(GITHUB));
    assert_eq!(origin("git@ghe.example.com:acme/widgets.git", GITHUB), elsewhere("ghe.example.com"));
}

#[test]
fn an_unreachable_api_is_a_transport_error_and_spends_a_call() {
    let budget = CallBudget::new(3);
    let repo = RepoId { owner: "o".into(), name: "r".into() };
    // Port 1 refuses connections at once on every platform CI uses.
    let client = GitHubClient::with_base("http://127.0.0.1:1", repo, Token::new("x").expect("token"), &budget)
        .expect("a client builds offline");
    let err = client.pull(7).unwrap_err();
    assert!(matches!(err, ApiError::Transport { .. }), "{err:?}");
    assert!(err.to_string().contains("/repos/o/r/pulls/7"), "{err}");
    assert!(!err.to_string().contains("Bearer"), "no token in errors");
    assert_eq!(budget.spent(), 1);

    // A spent budget never reaches the network.
    budget.spend().expect("second");
    budget.spend().expect("third");
    assert_eq!(client.pull(7), Err(ApiError::RateLimited));
}

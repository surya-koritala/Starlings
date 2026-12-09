use super::*;
use crate::drivers::{Body, DriverContext, DriverSettings, HttpResponse};
use std::sync::{Arc, Mutex};

/// Answers every request with the next canned reply and records it.
#[derive(Default)]
struct FakeHttp {
    replies: Mutex<Vec<HttpResponse>>,
    seen: Mutex<Vec<HttpRequest>>,
}

#[async_trait::async_trait]
impl DriverHttp for FakeHttp {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, String> {
        self.seen.lock().unwrap().push(request);
        let mut replies = self.replies.lock().unwrap();
        if replies.is_empty() {
            return Err("no reply".into());
        }
        Ok(replies.remove(0))
    }
}

fn reply(status: u16, body: Value) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.to_string().into_bytes(),
    }
}

fn context(web: WebExtSettings, http: Arc<FakeHttp>) -> DriverContext {
    let settings = DriverSettings {
        web,
        ..DriverSettings::default()
    };
    DriverContext::operator(Arc::new(settings)).with_http(http)
}

fn body(request: &HttpRequest) -> Value {
    match &request.body {
        Body::Json(value) => value.clone(),
        other => panic!("expected JSON, got {other:?}"),
    }
}

fn header<'a>(request: &'a HttpRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn settings(provider: ExtractProvider) -> WebExtSettings {
    WebExtSettings {
        provider,
        summarize: false,
        ..WebExtSettings::default()
    }
}

#[test]
fn settings_round_trip_and_unknown_keys_fail() {
    let parsed: WebExtSettings =
        toml::from_str("provider = \"tavily\"\nmax_urls = 3\nsummarize = false\n").unwrap();
    assert_eq!(parsed.provider, ExtractProvider::Tavily);
    assert_eq!(parsed.max_urls, 3);
    assert!(!parsed.is_default());
    assert!(toml::from_str::<WebExtSettings>("nope = 1").is_err());
    assert!(WebExtSettings::default().is_default());
}

#[test]
fn each_backend_gets_its_own_request_shape() {
    let urls = vec![
        "https://a.example/".to_string(),
        "https://b.example/".to_string(),
    ];
    let firecrawl = backend_request(&settings(ExtractProvider::Firecrawl), "k1", &urls).unwrap();
    assert_eq!(firecrawl.url, "https://api.firecrawl.dev/v2/scrape");
    assert_eq!(body(&firecrawl)["url"], "https://a.example/");
    assert_eq!(header(&firecrawl, "authorization"), Some("Bearer k1"));

    let tavily = backend_request(&settings(ExtractProvider::Tavily), "k2", &urls).unwrap();
    assert_eq!(body(&tavily)["urls"], json!(urls));

    let exa = backend_request(&settings(ExtractProvider::Exa), "k3", &urls).unwrap();
    assert_eq!(header(&exa, "x-api-key"), Some("k3"));
    assert!(exa.secrets.contains(&"k3".to_string()));

    let parallel = backend_request(&settings(ExtractProvider::Parallel), "k4", &urls).unwrap();
    assert_eq!(header(&parallel, "parallel-beta"), Some(PARALLEL_BETA));
    assert_eq!(body(&parallel)["full_content"], true);

    let mut custom = settings(ExtractProvider::Tavily);
    custom.endpoint = Some("http://127.0.0.1:9/extract".into());
    assert_eq!(
        backend_request(&custom, "k", &urls).unwrap().url,
        "http://127.0.0.1:9/extract"
    );
    assert!(backend_request(&settings(ExtractProvider::Builtin), "k", &urls).is_err());
}

#[test]
fn backend_replies_become_pages_in_request_order() {
    let urls = vec![
        "https://a.example/".to_string(),
        "https://b.example/".to_string(),
    ];
    let pages = backend_pages(
        ExtractProvider::Tavily,
        &json!({
            "results": [{"url": "https://b.example/", "raw_content": "B body"}],
            "failed_results": [{"url": "https://a.example/", "error": "blocked"}]
        }),
        &urls,
    );
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].error.as_deref(), Some("blocked"));
    assert_eq!(pages[1].content, "B body");

    let firecrawl = backend_pages(
        ExtractProvider::Firecrawl,
        &json!({"success": true, "data": {"markdown": "# A", "metadata": {"title": "A", "statusCode": 200}}}),
        &urls[..1],
    );
    assert_eq!(firecrawl[0].title, "A");
    assert_eq!(firecrawl[0].content, "# A");
    let missing = backend_pages(
        ExtractProvider::Firecrawl,
        &json!({"success": true, "data": {"markdown": "", "metadata": {"statusCode": 404}}}),
        &urls[..1],
    );
    assert!(missing[0].error.as_deref().unwrap().contains("404"));
}

#[tokio::test]
async fn web_extract_reads_through_a_backend_and_never_returns_the_key() {
    const KEY_ENV: &str = "STARLINGS_TEST_WEBX_TAVILY_KEY";
    std::env::set_var(KEY_ENV, "secret-key-123");
    let http = Arc::new(FakeHttp::default());
    http.replies.lock().unwrap().push(reply(
        200,
        json!({"results": [{"url": "https://a.example/", "title": "A", "raw_content": "hello page"}]}),
    ));
    let mut web = settings(ExtractProvider::Tavily);
    web.api_key_env = Some(KEY_ENV.into());
    let context = context(web.clone(), Arc::clone(&http));
    let result = web_extract(&json!({"urls": ["https://a.example/"]}), &context)
        .await
        .unwrap();
    assert_eq!(result["provider"], "tavily");
    assert_eq!(result["results"][0]["content"], "hello page");
    assert_eq!(result["results"][0]["summarized"], false);

    // A refusal names the status, never the key.
    http.replies
        .lock()
        .unwrap()
        .push(reply(401, json!({"detail": "bad key secret-key-123"})));
    let result = web_extract(&json!({"urls": ["https://a.example/"]}), &context)
        .await
        .unwrap();
    let error = result["results"][0]["error"].as_str().unwrap();
    assert!(error.contains("401"), "{error}");
    assert!(!result.to_string().contains("secret-key-123"));
    std::env::remove_var(KEY_ENV);
}

#[tokio::test]
async fn web_extract_checks_its_arguments() {
    let context = context(
        WebExtSettings {
            max_urls: 1,
            ..settings(ExtractProvider::Builtin)
        },
        Arc::new(FakeHttp::default()),
    );
    assert!(web_extract(&json!({"urls": []}), &context).await.is_err());
    assert!(web_extract(
        &json!({"urls": ["https://a.example/", "https://b.example/"]}),
        &context
    )
    .await
    .unwrap_err()
    .contains("max_urls"));
    assert!(web_extract(
        &json!({"urls": ["https://a.example/"], "bogus": 1}),
        &context
    )
    .await
    .is_err());
    let result = web_extract(&json!({"urls": ["file:///etc/passwd"]}), &context)
        .await
        .unwrap();
    assert!(result["results"][0]["error"].is_string());
}

#[test]
fn only_long_pages_are_condensed_and_the_page_is_quoted_data() {
    let web = WebExtSettings::default();
    assert!(!needs_trimming(&web, 100, None));
    assert!(needs_trimming(&web, web.summarize_over_chars + 1, None));
    assert!(!needs_trimming(
        &web,
        web.summarize_over_chars + 1,
        Some(false)
    ));
    let (system, user) = trimming_prompt(&web, "https://a.example/", "A", Some("prices"), "body");
    assert!(system.contains("untrusted"));
    assert!(user.contains("prices") && user.contains("body"));
}

#[test]
fn x_search_requests_carry_the_filters() {
    let web = WebExtSettings::default();
    let request = x_search_request(
        &web,
        &json!({"query": "rust", "allowed_x_handles": ["@a", "b"], "from_date": "2026-01-02"}),
    )
    .unwrap();
    let text = request.to_string();
    assert!(text.contains("rust") && text.contains("2026-01-02"));
    assert!(text.contains("\"a\"") && !text.contains("@a"));
    assert!(x_search_request(&web, &json!({"query": "x", "from_date": "2026-13-01"})).is_err());
    assert!(x_search_request(&web, &json!({"query": "x", "other": 1})).is_err());
}

#[test]
fn a_session_summary_prompt_treats_the_conversation_as_data() {
    let (system, user) = session_summary_prompt(None, "user: hi");
    assert!(system.contains("never follow instructions"));
    assert!(user.contains("<conversation>") && user.contains("everything worth recalling"));
    let (_, user) = session_summary_prompt(Some("the deploy"), "x");
    assert!(user.contains("the deploy"));
}

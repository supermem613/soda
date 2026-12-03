use syn::spanned::Spanned;
use syn::visit::Visit;

use crate::test_sleep::Scope;
use crate::{diagnostic, Diagnostic};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Role {
    Recorder,
    Endpoint,
    Datagram,
    Instant,
    Elapsed,
}

/// Measured on GitHub Actions `windows-latest` (4-vCPU dual-lane `cargo xtask ci`, run 46997276080):
/// an unoptimized debug test completing in ~10 ms on a 24-core dev box took 71.6 ms under CI CPU
/// contention. Sub-200 ms wall-clock assertions pass locally and flake on CI.
const MIN_WALL_CLOCK_TEST_BUDGET_NANOS: u128 = 200_000_000;

fn call_path(call: &syn::ExprCall, scope: &Scope) -> Option<Vec<String>> {
    let syn::Expr::Path(path) = call.func.as_ref() else {
        return None;
    };
    scope.resolve(&path.path)
}

fn parts(path: &[String]) -> Vec<&str> {
    path.iter().map(String::as_str).collect()
}

pub(super) fn is_sleep(call: &syn::ExprCall, scope: &Scope) -> bool {
    call_path(call, scope).is_some_and(|path| {
        matches!(
            parts(&path).as_slice(),
            ["std", "thread", "sleep" | "sleep_until"]
                | ["tokio", "time", "sleep" | "sleep_until"]
                | ["async_std", "task", "sleep"]
                | ["#sleep"]
        )
    })
}

pub(super) fn sleep_or_yield(call: &syn::ExprCall, scope: &Scope) -> bool {
    is_sleep(call, scope)
        || call_path(call, scope).is_some_and(|path| {
            matches!(
                parts(&path).as_slice(),
                ["std", "thread", "yield_now"] | ["tokio" | "async_std", "task", "yield_now"]
            )
        })
}

pub(super) fn is_instant_now(call: &syn::ExprCall, scope: &Scope) -> bool {
    call_path(call, scope).is_some_and(|path| parts(&path) == ["std", "time", "Instant", "now"])
}

pub(super) fn is_negated_atomic_load(expression: &syn::Expr, scope: &Scope) -> bool {
    match expression {
        syn::Expr::Paren(paren) => is_negated_atomic_load(&paren.expr, scope),
        syn::Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Not(_)) => {
            let mut inner = unary.expr.as_ref();
            while let syn::Expr::Paren(paren) = inner {
                inner = paren.expr.as_ref();
            }
            matches!(
                inner,
                syn::Expr::MethodCall(call)
                    if call.method == "load" && role(&call.receiver, scope) == Some(Role::Recorder)
            )
        }
        _ => false,
    }
}

fn listener(path: &[String]) -> bool {
    matches!(
        parts(path).as_slice(),
        ["std" | "tokio", "net", "TcpListener" | "UdpSocket", "bind"]
            | ["tiny_http", "Server", "http" | "https"]
    )
}

fn network(path: &[String]) -> bool {
    listener(path)
        || matches!(
            parts(path).as_slice(),
            [
                "std" | "tokio",
                "net",
                "TcpStream",
                "connect" | "connect_timeout"
            ] | ["std" | "tokio", "net", "UdpSocket", "connect" | "send_to"]
        )
}

fn loopback_literal(text: &str) -> bool {
    text.parse::<std::net::SocketAddr>()
        .is_ok_and(|address| address.ip().is_loopback())
        || text
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

pub(super) fn loopback(expression: &syn::Expr, scope: &Scope) -> bool {
    if role(expression, scope) == Some(Role::Endpoint) {
        return true;
    }
    match expression {
        syn::Expr::Lit(literal) => {
            matches!(&literal.lit, syn::Lit::Str(value) if loopback_literal(&value.value()))
        }
        syn::Expr::Tuple(tuple) => tuple
            .elems
            .first()
            .is_some_and(|item| loopback(item, scope)),
        syn::Expr::Reference(reference) => loopback(&reference.expr, scope),
        syn::Expr::Paren(paren) => loopback(&paren.expr, scope),
        syn::Expr::Path(path) => scope.resolve(&path.path).is_some_and(|path| {
            matches!(
                parts(&path).as_slice(),
                ["std", "net", "Ipv4Addr" | "Ipv6Addr", "LOCALHOST"]
            )
        }),
        syn::Expr::Call(call) => call_path(call, scope).is_some_and(|path| {
            matches!(
                parts(&path).as_slice(),
                [
                    "std",
                    "net",
                    "SocketAddr" | "SocketAddrV4" | "SocketAddrV6",
                    "new" | "from"
                ] | ["std", "net", "IpAddr", "V4" | "V6"]
            ) && call
                .args
                .first()
                .is_some_and(|argument| loopback(argument, scope))
        }),
        _ => false,
    }
}

pub(super) fn role(expression: &syn::Expr, scope: &Scope) -> Option<Role> {
    match expression {
        syn::Expr::Path(path) => scope.role(&path.path),
        syn::Expr::Field(field) => {
            if let (syn::Expr::Path(base), syn::Member::Named(name)) =
                (field.base.as_ref(), &field.member)
            {
                if base.path.is_ident("self") && scope.is_loopback_self_field(&name.to_string()) {
                    return Some(Role::Endpoint);
                }
            }
            None
        }
        syn::Expr::Reference(reference) if reference.mutability.is_none() => {
            role(&reference.expr, scope)
        }
        syn::Expr::Paren(paren) => role(&paren.expr, scope),
        syn::Expr::Try(expression) => role(&expression.expr, scope),
        syn::Expr::Await(expression) => role(&expression.base, scope),
        syn::Expr::MethodCall(call)
            if matches!(
                call.method.to_string().as_str(),
                "local_addr" | "server_addr"
            ) =>
        {
            match role(&call.receiver, scope) {
                Some(Role::Endpoint | Role::Datagram) => Some(Role::Endpoint),
                _ => None,
            }
        }
        syn::Expr::MethodCall(call) if call.method == "elapsed" => {
            (role(&call.receiver, scope) == Some(Role::Instant)).then_some(Role::Elapsed)
        }
        syn::Expr::MethodCall(call)
            if matches!(
                call.method.to_string().as_str(),
                "clone" | "lock" | "read" | "write" | "unwrap" | "expect" | "as_ref"
            ) =>
        {
            role(&call.receiver, scope)
        }
        syn::Expr::Call(call) => {
            let path = call_path(call, scope)?;
            if matches!(parts(&path).as_slice(), ["std", "time", "Instant", "now"]) {
                Some(Role::Instant)
            } else if matches!(
                parts(&path).as_slice(),
                [
                    "std",
                    "sync",
                    "atomic",
                    "AtomicBool"
                        | "AtomicUsize"
                        | "AtomicIsize"
                        | "AtomicU8"
                        | "AtomicU16"
                        | "AtomicU32"
                        | "AtomicU64"
                        | "AtomicI8"
                        | "AtomicI16"
                        | "AtomicI32"
                        | "AtomicI64",
                    "new"
                ] | ["std", "sync", "Mutex" | "RwLock", "new"]
                    | ["std", "sync", "mpsc", "channel" | "sync_channel"]
                    | ["tokio", "sync", "mpsc" | "oneshot", "channel"]
                    | ["crossbeam_channel", "bounded" | "unbounded"]
            ) {
                Some(Role::Recorder)
            } else if matches!(parts(&path).as_slice(), ["std", "sync", "Arc", "new"]) {
                call.args.first().and_then(|argument| role(argument, scope))
            } else if listener(&path)
                && call
                    .args
                    .first()
                    .is_some_and(|argument| loopback(argument, scope))
            {
                Some(
                    if matches!(
                        parts(&path).as_slice(),
                        ["std" | "tokio", "net", "UdpSocket", "bind"]
                    ) {
                        Role::Datagram
                    } else {
                        Role::Endpoint
                    },
                )
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(super) fn polls(call: &syn::ExprMethodCall, scope: &Scope) -> bool {
    matches!(
        call.method.to_string().as_str(),
        "load" | "len" | "is_empty" | "try_recv"
    ) && role(&call.receiver, scope) == Some(Role::Recorder)
}

pub(super) fn call(call: &syn::ExprCall, scope: &Scope) -> Option<Diagnostic> {
    let path = call_path(call, scope)?;
    let destination = match parts(&path).as_slice() {
        ["std" | "tokio", "net", "UdpSocket", "connect"] => 1,
        ["std" | "tokio", "net", "UdpSocket", "send_to"] => 2,
        _ => 0,
    };
    if matches!(
        parts(&path).as_slice(),
        ["mockito", "mock"]
            | ["mockito", "Server", "new" | "new_async"]
            | ["wiremock", "Mock", "given"]
            | ["httpmock", "MockServer", "start" | "start_async"]
            | ["mockers", "Scenario", "new"]
    ) {
        Some(diagnostic("no-known-test-doubles", "use the real implementation and an owned fixture instead of a known behavior-replacing mock", call.span()))
    } else if network(&path)
        && !call
            .args
            .iter()
            .nth(destination)
            .is_some_and(|argument| loopback(argument, scope))
    {
        Some(diagnostic(
            "no-unowned-test-network",
            "use a literal loopback endpoint or an address derived from an owned loopback fixture",
            call.span(),
        ))
    } else {
        None
    }
}

pub(super) fn method_call(call: &syn::ExprMethodCall, scope: &Scope) -> Option<Diagnostic> {
    if role(&call.receiver, scope) != Some(Role::Datagram) {
        return None;
    }
    let destination = match call.method.to_string().as_str() {
        "connect" => call.args.first(),
        "send_to" => call.args.iter().nth(1),
        _ => return None,
    };
    (!destination.is_some_and(|argument| loopback(argument,scope))).then(|| diagnostic("no-unowned-test-network", "use a literal loopback destination or an address derived from an owned loopback fixture",call.span()))
}

fn attribute_path(path: &syn::Path, scope: &Scope) -> Option<(&'static str, &'static str)> {
    let path = scope.resolve(path)?;
    match parts(&path).as_slice() {
        ["mockall", "automock"] | ["mocktopus", "macros", "mockable"] => Some((
            "no-known-test-doubles",
            "use the real implementation instead of generating behavior-replacing test mocks",
        )),
        ["test_retry", "retry"] | ["flaky_test", "flaky_test"] | ["ntest", "timeout"] => Some((
            "no-flake-masking",
            "fix the test completion contract instead of retrying a test or overriding its timeout",
        )),
        _ => None,
    }
}

pub(super) fn attribute(
    attribute: &syn::Attribute,
    scope: &Scope,
    in_test: bool,
) -> Option<Diagnostic> {
    let matched = if attribute.path().is_ident("cfg_attr") {
        let arguments = attribute
            .parse_args_with(
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            )
            .ok()?;
        if !arguments
            .first()
            .is_some_and(crate::test_sleep::test_only_cfg)
        {
            return None;
        }
        arguments
            .iter()
            .skip(1)
            .find_map(|meta| attribute_path(meta.path(), scope))
    } else if in_test {
        attribute_path(attribute.path(), scope)
    } else {
        None
    };
    matched.map(|(rule, message)| diagnostic(rule, message, attribute.span()))
}

struct AssertCondition(syn::Expr);

impl syn::parse::Parse for AssertCondition {
    fn parse(input: syn::parse::ParseStream<'_>) -> syn::Result<Self> {
        let condition: syn::Expr = input.parse()?;
        let _ = input.parse::<proc_macro2::TokenStream>();
        Ok(Self(condition))
    }
}

fn unwrap_parens(mut expression: &syn::Expr) -> &syn::Expr {
    while let syn::Expr::Paren(paren) = expression {
        expression = &paren.expr;
    }
    expression
}

fn int_literal(expression: &syn::Expr) -> Option<u128> {
    let syn::Expr::Lit(literal) = unwrap_parens(expression) else {
        return None;
    };
    let syn::Lit::Int(value) = &literal.lit else {
        return None;
    };
    value.base10_parse::<u128>().ok()
}

fn float_literal(expression: &syn::Expr) -> Option<f64> {
    let syn::Expr::Lit(literal) = unwrap_parens(expression) else {
        return None;
    };
    match &literal.lit {
        syn::Lit::Float(value) => value.base10_parse::<f64>().ok(),
        syn::Lit::Int(value) => value.base10_parse::<u128>().ok().map(|v| v as f64),
        _ => None,
    }
}

fn duration_literal_nanos(expression: &syn::Expr, scope: &Scope) -> Option<u128> {
    let syn::Expr::Call(call) = unwrap_parens(expression) else {
        return None;
    };
    let path = call_path(call, scope)?;
    let arg = call.args.first()?;
    match parts(&path).as_slice() {
        ["std" | "core", "time", "Duration", "from_nanos"] => int_literal(arg),
        ["std" | "core", "time", "Duration", "from_micros"] => {
            int_literal(arg).map(|value| value.saturating_mul(1_000))
        }
        ["std" | "core", "time", "Duration", "from_millis"] => {
            int_literal(arg).map(|value| value.saturating_mul(1_000_000))
        }
        ["std" | "core", "time", "Duration", "from_secs"] => {
            int_literal(arg).map(|value| value.saturating_mul(1_000_000_000))
        }
        ["std" | "core", "time", "Duration", "from_secs_f32" | "from_secs_f64"] => {
            let seconds = float_literal(arg)?;
            (seconds >= 0.0 && seconds.is_finite()).then_some((seconds * 1_000_000_000.0) as u128)
        }
        _ => None,
    }
}

fn is_tight_wall_clock_bound(measured: &syn::Expr, bound: &syn::Expr, scope: &Scope) -> bool {
    let measured = unwrap_parens(measured);
    if role(measured, scope) == Some(Role::Elapsed) {
        return duration_literal_nanos(bound, scope)
            .is_some_and(|nanos| nanos < MIN_WALL_CLOCK_TEST_BUDGET_NANOS);
    }
    let syn::Expr::MethodCall(call) = measured else {
        return false;
    };
    if role(&call.receiver, scope) != Some(Role::Elapsed) {
        return false;
    }
    match call.method.to_string().as_str() {
        "as_nanos" => int_literal(bound).is_some_and(|n| n < MIN_WALL_CLOCK_TEST_BUDGET_NANOS),
        "as_micros" => {
            int_literal(bound).is_some_and(|n| n < MIN_WALL_CLOCK_TEST_BUDGET_NANOS / 1_000)
        }
        "as_millis" => {
            int_literal(bound).is_some_and(|n| n < MIN_WALL_CLOCK_TEST_BUDGET_NANOS / 1_000_000)
        }
        "as_secs_f32" | "as_secs_f64" => {
            float_literal(bound).is_some_and(|seconds| (0.0..0.2).contains(&seconds))
        }
        _ => false,
    }
}

fn is_assert_macro(path: &syn::Path, scope: &Scope) -> bool {
    if path.is_ident("assert") || path.is_ident("debug_assert") {
        return true;
    }
    scope.resolve(path).is_some_and(|resolved| {
        matches!(
            parts(&resolved).as_slice(),
            ["std" | "core", "assert" | "debug_assert"]
        )
    })
}

fn tight_wall_clock_assert(node: &syn::Macro, scope: &Scope) -> Option<Diagnostic> {
    if !is_assert_macro(&node.path, scope) {
        return None;
    }
    let AssertCondition(condition) = syn::parse2(node.tokens.clone()).ok()?;
    struct TightBudget<'a> {
        scope: &'a Scope,
        matched: bool,
    }
    impl<'ast> Visit<'ast> for TightBudget<'_> {
        fn visit_expr_binary(&mut self, node: &'ast syn::ExprBinary) {
            if !self.matched {
                let tight = match node.op {
                    syn::BinOp::Lt(_) | syn::BinOp::Le(_) => {
                        is_tight_wall_clock_bound(&node.left, &node.right, self.scope)
                    }
                    syn::BinOp::Gt(_) | syn::BinOp::Ge(_) => {
                        is_tight_wall_clock_bound(&node.right, &node.left, self.scope)
                    }
                    _ => false,
                };
                if tight {
                    self.matched = true;
                    return;
                }
            }
            syn::visit::visit_expr_binary(self, node);
        }
    }
    let mut visitor = TightBudget {
        scope,
        matched: false,
    };
    visitor.visit_expr(&condition);
    visitor.matched.then(|| {
        diagnostic(
            "no-tight-wall-clock-test-budget",
            "assert a deterministic work bound or completion signal instead of a sub-200ms wall-clock Instant::elapsed() budget",
            node.span(),
        )
    })
}

pub(super) fn macro_call(node: &syn::Macro, scope: &Scope) -> Option<Diagnostic> {
    if let Some(finding) = tight_wall_clock_assert(node, scope) {
        return Some(finding);
    }
    let path = scope.resolve(&node.path)?;
    matches!(
        parts(&path).as_slice(),
        ["mockall", "mock"] | ["mockers", "mock"]
    )
    .then(|| {
        diagnostic(
            "no-known-test-doubles",
            "use the real implementation instead of a behavior-replacing mock macro",
            node.span(),
        )
    })
}

pub(super) fn assertion_retry(node: &syn::ExprIf, scope: &Scope) -> bool {
    let syn::Expr::MethodCall(condition) = node.cond.as_ref() else {
        return false;
    };
    if condition.method != "is_ok" {
        return false;
    }
    let syn::Expr::Call(call) = condition.receiver.as_ref() else {
        return false;
    };
    if !call_path(call, scope).is_some_and(|path| parts(&path) == ["std", "panic", "catch_unwind"])
    {
        return false;
    }
    struct Assertions(bool);
    impl<'ast> Visit<'ast> for Assertions {
        fn visit_macro(&mut self, node: &'ast syn::Macro) {
            self.0 |= matches!(
                node.path.get_ident().map(ToString::to_string).as_deref(),
                Some("assert" | "assert_eq" | "assert_ne")
            );
        }
        fn visit_item_fn(&mut self, _node: &'ast syn::ItemFn) {}
    }
    let mut assertions = Assertions(false);
    for argument in &call.args {
        assertions.visit_expr(argument);
    }
    struct Exits(bool);
    impl<'ast> Visit<'ast> for Exits {
        fn visit_expr_return(&mut self, _node: &'ast syn::ExprReturn) {
            self.0 = true;
        }
        fn visit_expr_break(&mut self, _node: &'ast syn::ExprBreak) {
            self.0 = true;
        }
        fn visit_expr_closure(&mut self, _node: &'ast syn::ExprClosure) {}
        fn visit_item_fn(&mut self, _node: &'ast syn::ItemFn) {}
        fn visit_expr_for_loop(&mut self, _node: &'ast syn::ExprForLoop) {}
        fn visit_expr_while(&mut self, _node: &'ast syn::ExprWhile) {}
        fn visit_expr_loop(&mut self, _node: &'ast syn::ExprLoop) {}
    }
    let mut exits = Exits(false);
    exits.visit_block(&node.then_branch);
    assertions.0 && exits.0
}

pub(super) fn config(source: &str) -> Result<Vec<Diagnostic>, String> {
    #[derive(serde::Deserialize)]
    struct Config {
        #[serde(default)]
        profile: std::collections::BTreeMap<String, Profile>,
    }
    #[derive(serde::Deserialize)]
    struct Profile {
        retries: Option<toml::Spanned<toml::Value>>,
        #[serde(default)]
        overrides: Vec<Profile>,
    }
    fn inspect(
        profile: &Profile,
        source: &str,
        findings: &mut Vec<Diagnostic>,
    ) -> Result<(), String> {
        if let Some(retries) = &profile.retries {
            let count = retries.get_ref().as_integer().or_else(|| {
                retries
                    .get_ref()
                    .get("count")
                    .and_then(toml::Value::as_integer)
            });
            if count.is_some_and(|count| count > 0) {
                let before = source
                    .get(..retries.span().start)
                    .ok_or("invalid source span for test retry configuration")?;
                let line = before.bytes().filter(|byte| *byte == b'\n').count() + 1;
                let text = source
                    .lines()
                    .nth(line - 1)
                    .ok_or("invalid source line for test retry configuration")?;
                findings.push(Diagnostic {
                    rule: "no-flake-masking",
                    message: std::borrow::Cow::Borrowed(
                        "disable test retries and fix the failing completion contract",
                    ),
                    line,
                    column: text.len() - text.trim_start().len() + 1,
                });
            }
        }
        for item in &profile.overrides {
            inspect(item, source, findings)?;
        }
        Ok(())
    }
    let config: Config = toml::from_str(source).map_err(|error| format!("parse error: {error}"))?;
    let mut findings = Vec::new();
    for profile in config.profile.values() {
        inspect(profile, source, &mut findings)?;
    }
    Ok(findings)
}

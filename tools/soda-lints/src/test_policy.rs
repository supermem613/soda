use syn::spanned::Spanned;
use syn::visit::Visit;

use crate::test_sleep::Scope;
use crate::{diagnostic, Diagnostic};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Role {
    Recorder,
    Endpoint,
    Datagram,
}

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
            if matches!(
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

pub(super) fn macro_call(node: &syn::Macro, scope: &Scope) -> Option<Diagnostic> {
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

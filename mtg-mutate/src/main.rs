//! `mtg-mutate SRC TABLE [DROPPED]`: every change a script can make to the
//! engine's code one at a time, all built into one engine and each turned
//! on when it is run.
//!
//! SRC is the `src` of a COPY of `mtg-engine`, which is rewritten in place:
//! at each place a change can be made the code asks `crate::mutant::is(ID)`
//! and does the changed thing if so ([`runtime.rs`]). TABLE gets a line for
//! each change: its id, file, line, kind, the function it is in, what the
//! code was and what it is instead, and where in the rewritten file it
//! stands. DROPPED is a list of ids, one a line, to leave out: those the
//! compiler would not take (`scripts/mutants.py` finds them by building).
//! The ids are the same whatever is dropped.
//!
//! The changes, each of one place:
//!
//! - `number`: a whole number written in the code is one more, or one less;
//! - `truth`: `true` is `false` and the other way about;
//! - `text`: a string is another (not the printed text or a description, and
//!   not what is only logged);
//! - `variant`: an enum's plain variant is the next of that enum;
//! - `negated`: a condition (of an `if`, a guard, a `match`'s arm, a side of
//!   `&&` or `||`, a closure that says yes or no, the last expression of a
//!   function that does) is the other way about; `==` is `!=`;
//! - `boundary`: `<` is `<=`, `>=` is `>`, and so on;
//! - `and-or`: `&&` is `||`, `any` is `all`, `min` is `max`, and the other
//!   way about;
//! - `arithmetic`: `+` is `-`, `*` is `+`, `/` is `*`, `+=` is `-=`, and so on;
//! - `left out`: a statement is not done; a thing of a list is not in it; an
//!   arm of a `match` that another arm would stand in for, or an alternative
//!   of a pattern, is not there; `Some(x)`, or what an `if let Some` looks at,
//!   is `None`;
//! - `returns at once`: a function does nothing, or returns none, nothing,
//!   `true`, `false`, 0 or 1 at once;
//! - `player`: a player handed to a function is the other one.
//!
//! Left alone, and why: patterns, types, constants and `const fn`s (counted,
//! kind `constant`: no switch can stand in one, `scripts/mutants.py` builds
//! each by itself); `assert!` and `debug_assert!`, which say what is so and
//! do not play; `format!` and what is handed to the log; code only a test or
//! a proof is built with; and the files the caller leaves out by name in
//! [`LEFT_OUT`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};

use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{BinOp, Expr, Lit, Stmt, Token, UnOp};

/// Files that play no game: what checks one, what shows one, and the proofs.
const LEFT_OUT: &[&str] = &["proofs", "invariants", "view.rs", "mutant.rs", "lib.rs"];

/// Methods that only write the log, by name.
const LOGS: &[&str] = &["log", "log_public", "log_private", "log_event"];

/// Fields that hold what is printed and not what is played.
const PRINTED: &[&str] = &["oracle_text", "description"];

/// Methods whose closure says yes or no.
const ASKS: &[&str] = &["filter", "any", "all", "position", "find", "retain", "take_while", "skip_while", "rposition", "is_some_and", "is_none_or", "partition"];

/// Names of values that are a player.
const PLAYERS: &[&str] = &["controller", "owner", "player", "caster", "opponent", "you", "active", "active_player", "defender", "defending", "attacker_controller", "chooser", "searcher", "target_player", "priority_player"];

struct Change {
    id: u32,
    line: usize,
    kind: &'static str,
    function: String,
    was: String,
    now: String,
    /// Where in the source.
    at: Range<usize>,
}

/// Text put around a piece of the source.
struct Wrap {
    at: Range<usize>,
    pre: String,
    post: String,
}

struct File<'a> {
    source: &'a str,
    /// Each enum's plain variants, in order, by the enum's name.
    variants: &'a BTreeMap<String, Vec<String>>,
    dropped: &'a BTreeSet<u32>,
    next: &'a mut u32,
    changes: Vec<Change>,
    wraps: Vec<Wrap>,
    replaced: Vec<(Range<usize>, String)>,
    /// The functions and types the walk is in.
    path: Vec<String>,
    /// Expressions already turned the other way about.
    negated: BTreeSet<(usize, usize)>,
    /// Inside a constant: nothing can be asked there.
    constant: bool,
    /// Statements that must leave the block they end: the `else` of a `let`.
    leaves: BTreeSet<usize>,
}

fn at(node: &impl Spanned) -> Range<usize> {
    node.span().byte_range()
}

fn has_let(e: &Expr) -> bool {
    struct Finds(bool);
    impl Visit<'_> for Finds {
        fn visit_expr_let(&mut self, _: &syn::ExprLet) { self.0 = true; }
        fn visit_expr_closure(&mut self, _: &syn::ExprClosure) {}
        fn visit_block(&mut self, _: &syn::Block) {}
    }
    let mut f = Finds(false);
    f.visit_expr(e);
    f.0
}

fn returns_inside(e: &Expr) -> bool {
    struct Finds(bool);
    impl Visit<'_> for Finds {
        fn visit_expr_return(&mut self, _: &syn::ExprReturn) { self.0 = true; }
        fn visit_expr_closure(&mut self, _: &syn::ExprClosure) {}
    }
    let mut f = Finds(false);
    f.visit_expr(e);
    f.0
}

/// Built only for a test or a proof.
fn only_checked(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        if a.path().is_ident("test") {
            return true;
        }
        let syn::Meta::List(list) = &a.meta else { return false };
        let words = list.tokens.to_string();
        a.path().is_ident("cfg") && matches!(words.trim(), "test" | "kani" | "verus_only")
            || a.path().is_ident("cfg") && words.starts_with("any") && (words.contains("test") || words.contains("kani"))
    })
}

fn last(path: &syn::Path) -> String {
    path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default()
}

impl File<'_> {
    fn text(&self, r: &Range<usize>) -> String {
        self.source[r.clone()].to_string()
    }

    /// A new change, and its id if it is to be built.
    fn change(&mut self, kind: &'static str, at: &Range<usize>, was: String, now: String) -> Option<u32> {
        let id = *self.next;
        *self.next += 1;
        let kind = if self.constant { "constant" } else { kind };
        let short = |s: String| {
            let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
            if s.chars().count() > 90 { format!("{}...", s.chars().take(87).collect::<String>()) } else { s }
        };
        self.changes.push(Change {
            id, kind, was: short(was), now: short(now), at: at.clone(),
            line: self.source[..at.start].matches('\n').count() + 1,
            function: self.path.join("::"),
        });
        (!self.constant && !self.dropped.contains(&id)).then_some(id)
    }

    fn wrap(&mut self, at: &Range<usize>, pre: String, post: impl Into<String>) {
        self.wraps.push(Wrap { at: at.clone(), pre, post: post.into() });
    }

    /// The yes or no at `r` the other way about.
    fn negate(&mut self, r: &Range<usize>, now: String) {
        if !self.negated.insert((r.start, r.end)) {
            return;
        }
        let was = self.text(r);
        if let Some(id) = self.change("negated", r, was, now) {
            self.wrap(r, "((".into(), format!(") != crate::mutant::is({id}))"));
        }
    }

    /// Each part of a condition the other way about: a side of `&&` or
    /// `||`, each by itself, and what is neither. A comparison is turned
    /// where it is visited.
    fn condition(&mut self, e: &Expr) {
        match e {
            Expr::Paren(p) => self.condition(&p.expr),
            Expr::Let(_) => {}
            Expr::Binary(b) if matches!(b.op, BinOp::And(_) | BinOp::Or(_)) => {
                self.condition(&b.left);
                self.condition(&b.right);
            }
            Expr::Binary(b) if matches!(b.op, BinOp::Eq(_) | BinOp::Ne(_) | BinOp::Lt(_) | BinOp::Le(_) | BinOp::Gt(_) | BinOp::Ge(_)) => {}
            Expr::Lit(_) => {}
            // Its branches are values of their own.
            Expr::If(_) | Expr::Match(_) | Expr::Block(_) => {}
            _ => {
                let r = at(e);
                let was = self.text(&r);
                let now = was.strip_prefix('!').map_or_else(|| format!("!({was})"), str::to_string);
                self.negate(&r, now);
            }
        }
    }

    /// The player at `e`, if its name says it is one, the other one.
    fn player(&mut self, e: &Expr) {
        let name = match e {
            Expr::Path(p) if p.path.segments.len() == 1 => last(&p.path),
            Expr::Field(f) => match &f.member { syn::Member::Named(n) => n.to_string(), syn::Member::Unnamed(_) => return },
            _ => return,
        };
        if PLAYERS.contains(&name.as_str()) {
            let r = at(e);
            let was = self.text(&r);
            if let Some(id) = self.change("player", &r, was.clone(), format!("the opponent of {was}")) {
                self.wrap(&r, format!("crate::mutant::other({id}, "), ")");
            }
        }
    }

    fn body(&mut self, sig: &syn::Signature, block: &syn::Block) {
        if sig.constness.is_some() {
            self.constant = true;
            visit::visit_block(self, block);
            self.constant = false;
            return;
        }
        let start = at(block).start + 1;
        let returns: Vec<&str> = match &sig.output {
            syn::ReturnType::Default => vec![""],
            syn::ReturnType::Type(_, t) => match &**t {
                syn::Type::Path(p) => match last(&p.path).as_str() {
                    "bool" => vec!["true", "false"],
                    "Option" => vec!["None"],
                    "Vec" => vec!["Vec::new()"],
                    "u8" | "u16" | "u32" | "u64" | "usize" | "i32" | "i64" => vec!["0", "1"],
                    _ => vec![],
                },
                _ => vec![],
            },
        };
        if !block.stmts.is_empty() {
            for value in returns {
                let r = start..start;
                let now = format!("return {value}").trim().to_string();
                if let Some(id) = self.change("returns at once", &r, sig.ident.to_string(), now.clone()) {
                    self.replaced.push((r, format!(" if crate::mutant::is({id}) {{ {now}; }}")));
                }
            }
        }
        if matches!(&sig.output, syn::ReturnType::Type(_, t) if matches!(&**t, syn::Type::Path(p) if p.path.is_ident("bool"))) {
            if let Some(Stmt::Expr(e, None)) = block.stmts.last() {
                self.condition(e);
            }
        }
        visit::visit_block(self, block);
    }

    fn elements(&mut self, list: &Punctuated<Expr, Token![,]>, whole: &Range<usize>) {
        let mut places = Vec::new();
        for (i, e) in list.iter().enumerate() {
            let r = at(e);
            let was = self.text(&r);
            if let Some(id) = self.change("left out", &r, was, "not in the list".into()) {
                places.push(format!("({id}, {i})"));
            }
        }
        if !places.is_empty() {
            self.wrap(whole, format!("crate::mutant::without(&[{}], ", places.join(", ")), ")");
        }
        for e in list {
            self.player(e);
            self.visit_expr(e);
        }
    }

    fn some(&mut self, e: &Expr) {
        let r = at(e);
        let was = self.text(&r);
        if let Some(id) = self.change("left out", &r, was, "None".into()) {
            self.wrap(&r, format!("crate::mutant::none({id}, "), ")");
        }
    }
}

impl<'ast> Visit<'ast> for File<'_> {
    fn visit_attribute(&mut self, _: &'ast syn::Attribute) {}
    fn visit_type(&mut self, _: &'ast syn::Type) {}
    fn visit_path(&mut self, _: &'ast syn::Path) {}
    fn visit_generics(&mut self, _: &'ast syn::Generics) {}
    fn visit_pat(&mut self, _: &'ast syn::Pat) {}

    fn visit_item(&mut self, item: &'ast syn::Item) {
        let attrs: &[syn::Attribute] = match item {
            syn::Item::Fn(i) => &i.attrs,
            syn::Item::Mod(i) => &i.attrs,
            syn::Item::Impl(i) => &i.attrs,
            syn::Item::Const(i) => &i.attrs,
            syn::Item::Static(i) => &i.attrs,
            syn::Item::Struct(_) | syn::Item::Enum(_) | syn::Item::Use(_) | syn::Item::Type(_) | syn::Item::Macro(_) => return,
            _ => &[],
        };
        if !only_checked(attrs) {
            visit::visit_item(self, item);
        }
    }

    fn visit_item_const(&mut self, i: &'ast syn::ItemConst) {
        self.path.push(i.ident.to_string());
        let was = std::mem::replace(&mut self.constant, true);
        self.visit_expr(&i.expr);
        self.constant = was;
        self.path.pop();
    }

    fn visit_item_static(&mut self, i: &'ast syn::ItemStatic) {
        self.path.push(i.ident.to_string());
        let was = std::mem::replace(&mut self.constant, true);
        self.visit_expr(&i.expr);
        self.constant = was;
        self.path.pop();
    }

    fn visit_impl_item_const(&mut self, i: &'ast syn::ImplItemConst) {
        self.path.push(i.ident.to_string());
        let was = std::mem::replace(&mut self.constant, true);
        self.visit_expr(&i.expr);
        self.constant = was;
        self.path.pop();
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        // How a value is written out is not a rule.
        if i.trait_.as_ref().is_some_and(|(_, t, _)| matches!(last(t).as_str(), "Debug" | "Display" | "Serialize" | "Deserialize")) {
            return;
        }
        let name = match &*i.self_ty { syn::Type::Path(p) => last(&p.path), _ => String::new() };
        self.path.push(name);
        for item in &i.items {
            self.visit_impl_item(item);
        }
        self.path.pop();
    }

    fn visit_item_trait(&mut self, i: &'ast syn::ItemTrait) {
        self.path.push(i.ident.to_string());
        for item in &i.items {
            if let syn::TraitItem::Fn(f) = item {
                if let Some(block) = &f.default {
                    self.path.push(f.sig.ident.to_string());
                    self.body(&f.sig, block);
                    self.path.pop();
                }
            }
        }
        self.path.pop();
    }

    fn visit_item_fn(&mut self, i: &'ast syn::ItemFn) {
        self.path.push(i.sig.ident.to_string());
        self.body(&i.sig, &i.block);
        self.path.pop();
    }

    fn visit_impl_item_fn(&mut self, i: &'ast syn::ImplItemFn) {
        if only_checked(&i.attrs) {
            return;
        }
        self.path.push(i.sig.ident.to_string());
        self.body(&i.sig, &i.block);
        self.path.pop();
    }

    fn visit_stmt(&mut self, s: &'ast Stmt) {
        match s {
            Stmt::Local(l) => {
                if only_checked(&l.attrs) {
                    return;
                }
                if let Some(init) = &l.init {
                    if init.diverge.is_some() && self.source[at(&l.pat)].starts_with("Some") {
                        self.some(&init.expr);
                    }
                    self.player(&init.expr);
                    if let Some((_, otherwise)) = &init.diverge {
                        if let Expr::Block(b) = &**otherwise {
                            self.leaves.extend(b.block.stmts.last().map(|s| at(s).start));
                        }
                    }
                }
                visit::visit_stmt(self, s);
            }
            Stmt::Expr(e, Some(_)) => {
                let logs = matches!(e, Expr::MethodCall(m) if LOGS.contains(&m.method.to_string().as_str()));
                let assigns = |b: &syn::ExprBinary| matches!(b.op, BinOp::AddAssign(_) | BinOp::SubAssign(_) | BinOp::BitOrAssign(_) | BinOp::BitAndAssign(_));
                let does = match e {
                    Expr::Call(_) | Expr::MethodCall(_) | Expr::Assign(_) | Expr::Return(_) | Expr::Break(_) | Expr::Continue(_) => !logs,
                    Expr::Binary(b) => assigns(b),
                    Expr::Try(_) => true,
                    _ => false,
                };
                let attributed = matches!(e, Expr::Call(syn::ExprCall { attrs, .. }) | Expr::MethodCall(syn::ExprMethodCall { attrs, .. }) if only_checked(attrs));
                if attributed {
                    return;
                }
                if does && !self.leaves.contains(&at(s).start) {
                    let r = at(s);
                    let was = self.text(&r);
                    if let Some(id) = self.change("left out", &r, was, "not done".into()) {
                        self.wrap(&r, format!("if !crate::mutant::is({id}) {{ "), " }");
                    }
                }
                visit::visit_stmt(self, s);
            }
            _ => visit::visit_stmt(self, s),
        }
    }

    fn visit_expr_repeat(&mut self, e: &'ast syn::ExprRepeat) {
        self.visit_expr(&e.expr);
    }

    fn visit_field_value(&mut self, f: &'ast syn::FieldValue) {
        if let syn::Member::Named(n) = &f.member {
            if PRINTED.contains(&n.to_string().as_str()) {
                return;
            }
        }
        if f.colon_token.is_some() {
            self.player(&f.expr);
            self.visit_expr(&f.expr);
        }
    }

    fn visit_expr(&mut self, e: &'ast Expr) {
        let r = at(e);
        match e {
            Expr::Lit(l) => match &l.lit {
                Lit::Int(n) => {
                    let Ok(v) = n.base10_parse::<u128>() else { return };
                    let suffix = n.suffix();
                    let mut others = vec![v + 1];
                    others.extend(v.checked_sub(1));
                    let mut pre = String::new();
                    for o in others {
                        let now = format!("{o}{suffix}");
                        if let Some(id) = self.change("number", &r, n.to_string(), now.clone()) {
                            let _ = write!(pre, "if crate::mutant::is({id}) {{ {now} }} else ");
                        }
                    }
                    if !pre.is_empty() {
                        self.wrap(&r, format!("({pre}{{ "), " })");
                    }
                }
                Lit::Bool(b) => {
                    if let Some(id) = self.change("truth", &r, b.value.to_string(), (!b.value).to_string()) {
                        self.wrap(&r, "(".into(), format!(" != crate::mutant::is({id}))"));
                    }
                }
                Lit::Str(s) => {
                    let now = format!("{:?}", format!("{}~", s.value()));
                    let was = self.text(&r);
                    if let Some(id) = self.change("text", &r, was, now.clone()) {
                        self.wrap(&r, format!("(if crate::mutant::is({id}) {{ {now} }} else {{ "), " })");
                    }
                }
                _ => {}
            },
            Expr::Path(p) => {
                let segments: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
                if let [.., of, name] = segments.as_slice() {
                    if let Some(all) = self.variants.get(of) {
                        if let Some(i) = all.iter().position(|v| v == name).filter(|_| all.len() > 1) {
                            let was = self.text(&r);
                            let now = format!("{}{}", was.strip_suffix(name.as_str()).expect("its last word"), all[(i + 1) % all.len()]);
                            if let Some(id) = self.change("variant", &r, was, now.clone()) {
                                self.wrap(&r, format!("(if crate::mutant::is({id}) {{ {now} }} else {{ "), " })");
                            }
                        }
                    }
                }
            }
            Expr::Call(c) => {
                let some = matches!(&*c.func, Expr::Path(p) if p.path.is_ident("Some"));
                if some && c.args.len() == 1 {
                    let was = self.text(&r);
                    if let Some(id) = self.change("left out", &r, was, "None".into()) {
                        self.wrap(&r, format!("(if crate::mutant::is({id}) {{ None }} else {{ "), " })");
                    }
                }
                if !matches!(&*c.func, Expr::Path(_)) {
                    self.visit_expr(&c.func);
                }
                for a in &c.args {
                    self.player(a);
                    self.visit_expr(a);
                }
            }
            Expr::MethodCall(m) => {
                let name = m.method.to_string();
                if LOGS.contains(&name.as_str()) {
                    return;
                }
                let only = m.args.first().filter(|_| m.args.len() == 1);
                match (name.as_str(), only) {
                    ("min" | "max", Some(a)) => {
                        let was = self.text(&r);
                        let now = was.replacen(&format!(".{name}("), if name == "min" { ".max(" } else { ".min(" }, 1);
                        if let Some(id) = self.change("and-or", &r, was, now) {
                            self.wrap(&r, format!("crate::mutant::{name}({id}, "), "");
                            self.replaced.push((at(&m.receiver).end..at(a).start, ", ".into()));
                        }
                    }
                    ("any" | "all", Some(Expr::Closure(c))) if !returns_inside(&c.body) => {
                        let was = self.text(&r);
                        let now = was.replacen(&format!(".{name}("), if name == "any" { ".all(" } else { ".any(" }, 1);
                        if let Some(id) = self.change("and-or", &r, was, now) {
                            self.wrap(&r, "((".into(), format!(") != crate::mutant::is({id}))"));
                            self.wrap(&at(&c.body), "((".into(), format!(") != crate::mutant::is({id}))"));
                        }
                    }
                    _ => {}
                }
                self.visit_expr(&m.receiver);
                for a in &m.args {
                    if let (Expr::Closure(c), true) = (a, ASKS.contains(&name.as_str())) {
                        if let Expr::Block(b) = &*c.body {
                            if let Some(Stmt::Expr(tail, None)) = b.block.stmts.last() {
                                self.condition(tail);
                            }
                        } else {
                            self.condition(&c.body);
                        }
                    }
                    self.player(a);
                    self.visit_expr(a);
                }
            }
            Expr::Binary(b) => {
                let (left, right) = (at(&b.left), at(&b.right));
                let between = left.end..right.start;
                let spelled = |op: &str| format!("{} {op} {}", &self.source[left.clone()], &self.source[right.clone()]);
                let was = self.text(&r);
                let function = match b.op {
                    BinOp::And(_) | BinOp::Or(_) => {
                        if !has_let(e) {
                            let now = spelled(if matches!(b.op, BinOp::And(_)) { "||" } else { "&&" });
                            if let Some(id) = self.change("and-or", &r, was, now) {
                                let turned = format!(") != crate::mutant::is({id}))");
                                self.wrap(&r, "((".into(), turned.clone());
                                self.wrap(&left, "((".into(), turned.clone());
                                self.wrap(&right, "((".into(), turned);
                            }
                        }
                        None
                    }
                    BinOp::Eq(_) => { let now = spelled("!="); self.negate(&r, now); None }
                    BinOp::Ne(_) => { let now = spelled("=="); self.negate(&r, now); None }
                    BinOp::Lt(_) => { let now = spelled(">="); self.negate(&r, now); Some(("boundary", "lt", spelled("<="))) }
                    BinOp::Le(_) => { let now = spelled(">"); self.negate(&r, now); Some(("boundary", "le", spelled("<"))) }
                    BinOp::Gt(_) => { let now = spelled("<="); self.negate(&r, now); Some(("boundary", "gt", spelled(">="))) }
                    BinOp::Ge(_) => { let now = spelled("<"); self.negate(&r, now); Some(("boundary", "ge", spelled(">"))) }
                    BinOp::Add(_) => Some(("arithmetic", "add", spelled("-"))),
                    BinOp::Sub(_) => Some(("arithmetic", "sub", spelled("+"))),
                    BinOp::Mul(_) => Some(("arithmetic", "mul", spelled("+"))),
                    BinOp::Div(_) => Some(("arithmetic", "div", spelled("*"))),
                    BinOp::Rem(_) => Some(("arithmetic", "rem", spelled("/"))),
                    BinOp::AddAssign(_) => Some(("arithmetic", "add_assign", spelled("-="))),
                    BinOp::SubAssign(_) => Some(("arithmetic", "sub_assign", spelled("+="))),
                    _ => None,
                };
                if let Some((kind, name, now)) = function {
                    let was = self.text(&r);
                    if let Some(id) = self.change(kind, &r, was, now) {
                        let (first, middle, end) = match kind {
                            "boundary" => ("&(", "), &(", "))"),
                            _ if name.ends_with("_assign") => ("&mut (", "), ", ")"),
                            _ => ("", ", ", ")"),
                        };
                        self.wrap(&r, format!("crate::mutant::{name}({id}, {first}"), end);
                        self.replaced.push((between, middle.into()));
                    }
                }
                self.visit_expr(&b.left);
                self.visit_expr(&b.right);
            }
            Expr::Unary(u) => {
                if matches!(u.op, UnOp::Not(_)) && !self.negated.contains(&(r.start, r.end)) {
                    let now = self.text(&at(&u.expr));
                    self.negate(&r, now);
                }
                visit::visit_expr(self, e);
            }
            Expr::If(i) => {
                if let Expr::Let(l) = &*i.cond {
                    if self.source[at(&l.pat)].starts_with("Some") {
                        self.some(&l.expr);
                    }
                }
                self.condition(&i.cond);
                visit::visit_expr(self, e);
            }
            Expr::While(w) => {
                if let Expr::Let(l) = &*w.cond {
                    if self.source[at(&l.pat)].starts_with("Some") {
                        self.some(&l.expr);
                    }
                }
                self.condition(&w.cond);
                visit::visit_expr(self, e);
            }
            Expr::Match(m) => {
                self.visit_expr(&m.expr);
                // An arm can be left out where another takes what it took:
                // the last one, if it takes anything.
                let anything = m.arms.last().is_some_and(|a| a.guard.is_none() && match &a.pat {
                    syn::Pat::Wild(_) => true,
                    syn::Pat::Ident(p) => p.subpat.is_none() && p.ident.to_string().starts_with(char::is_lowercase),
                    _ => false,
                });
                for (i, arm) in m.arms.iter().enumerate() {
                    if only_checked(&arm.attrs) {
                        continue;
                    }
                    let pat = at(&arm.pat);
                    let was = self.text(&pat);
                    let can = arm.guard.is_some() || anything && i + 1 < m.arms.len();
                    let id = if can { self.change("left out", &pat, was, "no such arm".into()) } else { None };
                    match (&arm.guard, id) {
                        (Some((_, g)), id) => {
                            if let Some(id) = id {
                                self.wrap(&at(&**g), format!("!crate::mutant::is({id}) && ("), ")");
                            }
                            self.condition(g);
                            self.visit_expr(g);
                        }
                        (None, Some(id)) => self.wrap(&pat, String::new(), format!(" if !crate::mutant::is({id})")),
                        (None, None) => {}
                    }
                    self.player(&arm.body);
                    self.visit_expr(&arm.body);
                }
            }
            Expr::Macro(m) => match last(&m.mac.path).as_str() {
                "vec" => {
                    let list = Punctuated::<Expr, Token![,]>::parse_terminated;
                    if let Ok(list) = list.parse2(m.mac.tokens.clone()) {
                        if !list.is_empty() {
                            self.elements(&list, &r);
                        }
                    } else if let Ok((what, many)) = (|input: syn::parse::ParseStream| {
                        let what: Expr = input.parse()?;
                        input.parse::<Token![;]>()?;
                        Ok((what, input.parse::<Expr>()?))
                    }).parse2(m.mac.tokens.clone()) {
                        self.visit_expr(&what);
                        self.visit_expr(&many);
                    }
                }
                "matches" => {
                    let parsed = (|input: syn::parse::ParseStream| {
                        let of: Expr = input.parse()?;
                        input.parse::<Token![,]>()?;
                        let pat = syn::Pat::parse_multi_with_leading_vert(input)?;
                        let guard: Option<Expr> = if input.parse::<Option<Token![if]>>()?.is_some() { Some(input.parse()?) } else { None };
                        input.parse::<Option<Token![,]>>()?;
                        Ok((of, pat, guard))
                    }).parse2(m.mac.tokens.clone());
                    let Ok((of, pat, guard)) = parsed else { return };
                    let was = self.text(&r);
                    self.negate(&r, format!("!{was}"));
                    if let (syn::Pat::Or(or), None) = (&pat, &guard) {
                        for case in &or.cases {
                            let case_at = at(case);
                            let was = self.text(&case_at);
                            if let Some(id) = self.change("left out", &case_at, was.clone(), "no such alternative".into()) {
                                let again = format!("matches!({}, {was})", self.text(&at(&of)));
                                self.wrap(&r, "(".into(), format!(" && !(crate::mutant::is({id}) && {again}))"));
                            }
                        }
                    }
                    self.visit_expr(&of);
                    if let Some(g) = &guard {
                        self.condition(g);
                        self.visit_expr(g);
                    }
                }
                _ => {}
            },
            _ => visit::visit_expr(self, e),
        }
    }
}

/// The source with every wrap and replacement in it, and where each change
/// ends up.
fn written(source: &str, wraps: &[Wrap], replaced: &[(Range<usize>, String)]) -> (String, Vec<(usize, usize)>) {
    // What is put in, where, in which order: what ends there, inner first;
    // what is replaced; what begins there, outer first.
    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    enum At { Ends(std::cmp::Reverse<usize>, std::cmp::Reverse<usize>), Replaced(usize), Begins(std::cmp::Reverse<usize>, usize) }
    let mut puts: Vec<(usize, At)> = Vec::new();
    for (i, w) in wraps.iter().enumerate() {
        puts.push((w.at.start, At::Begins(std::cmp::Reverse(w.at.end), i)));
        puts.push((w.at.end, At::Ends(std::cmp::Reverse(w.at.start), std::cmp::Reverse(i))));
    }
    for (i, (r, _)) in replaced.iter().enumerate() {
        puts.push((r.start, At::Replaced(i)));
    }
    puts.sort();
    let mut out = String::with_capacity(source.len() * 2);
    let mut cursor = 0;
    // For each byte of the source that something was put at, where it went.
    let mut moved = Vec::new();
    for (pos, what) in &puts {
        if *pos > cursor {
            out.push_str(&source[cursor..*pos]);
            cursor = *pos;
        }
        moved.push((*pos, out.len()));
        match what {
            At::Ends(_, i) => out.push_str(&wraps[i.0].post),
            At::Begins(_, i) => out.push_str(&wraps[*i].pre),
            At::Replaced(i) => {
                out.push_str(&replaced[*i].1);
                cursor = replaced[*i].0.end.max(cursor);
            }
        }
        moved.push((*pos, out.len()));
    }
    out.push_str(&source[cursor..]);
    moved.push((source.len(), out.len()));
    (out, moved)
}

/// Where the source's `r` stands in what was written.
fn stands(moved: &[(usize, usize)], r: &Range<usize>) -> (usize, usize) {
    let first = moved.iter().find(|(from, _)| *from >= r.start).map_or(0, |(from, to)| to - (from - r.start).min(*to));
    let last = moved.iter().rev().find(|(from, _)| *from <= r.end).map_or(0, |(from, to)| to + (r.end - from));
    (first, last.max(first + 1))
}

/// Where a constant's `r` stands: nothing is written inside a constant, so it
/// is as far past the last thing written before it as it was in the source.
fn stands_whole(moved: &[(usize, usize)], r: &Range<usize>) -> (usize, usize) {
    let first = moved.iter().rev().find(|(from, _)| *from <= r.start).map_or(r.start, |(from, to)| to + (r.start - from));
    (first, first + r.len())
}

fn sources(dir: &Path, root: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).expect("a directory").map(|e| e.expect("an entry").path()).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().expect("a name").to_string_lossy().to_string();
        if LEFT_OUT.contains(&name.as_str()) {
            continue;
        }
        if p.is_dir() {
            sources(&p, root, out);
        } else if name.ends_with(".rs") {
            out.push(p);
        }
    }
}

fn enums(dir: &Path, found: &mut BTreeMap<String, Vec<String>>) {
    let mut files = Vec::new();
    sources(dir, dir, &mut files);
    for f in files {
        let text = std::fs::read_to_string(&f).expect("a source");
        for item in syn::parse_file(&text).expect("Rust").items {
            if let syn::Item::Enum(e) = item {
                let plain: Vec<String> = e.variants.iter().filter(|v| matches!(v.fields, syn::Fields::Unit)).map(|v| v.ident.to_string()).collect();
                found.insert(e.ident.to_string(), plain);
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, src, table, rest @ ..] = args.as_slice() else { panic!("mtg-mutate SRC TABLE [DROPPED]") };
    let src = Path::new(src);
    let dropped: BTreeSet<u32> = rest.first().map(|f| std::fs::read_to_string(f).expect("the ids dropped")
        .split_whitespace().map(|n| n.parse().expect("an id")).collect()).unwrap_or_default();
    let mut variants = BTreeMap::new();
    enums(src, &mut variants);
    let mut files = Vec::new();
    sources(src, src, &mut files);
    let mut next = 1;
    let mut out = String::new();
    for f in files {
        let source = std::fs::read_to_string(&f).expect("a source");
        let parsed = syn::parse_file(&source).expect("Rust");
        if only_checked(&parsed.attrs) {
            continue;
        }
        let mut file = File {
            source: &source, variants: &variants, dropped: &dropped, next: &mut next, changes: Vec::new(), wraps: Vec::new(),
            replaced: Vec::new(), path: Vec::new(), negated: BTreeSet::new(), constant: false, leaves: BTreeSet::new(),
        };
        file.visit_file(&parsed);
        let (text, moved) = written(&source, &file.wraps, &file.replaced);
        let rel = f.strip_prefix(src).expect("under it").display().to_string();
        for c in &file.changes {
            let (from, to) = if c.kind == "constant" { stands_whole(&moved, &c.at) } else { stands(&moved, &c.at) };
            assert!(c.kind != "constant" || text[from..to] == c.was, "{rel}:{}: {} is not where it is said to be", c.line, c.was);
            let state = if c.kind == "constant" { "constant" } else if dropped.contains(&c.id) { "dropped" } else { "built" };
            writeln!(out, "{}\t{rel}\t{}\t{}\t{}\t{}\t{}\t{state}\t{from}\t{to}", c.id, c.line, c.kind, c.function,
                c.was.replace('\t', " "), c.now.replace('\t', " ")).expect("a string");
        }
        std::fs::write(&f, text).expect("written");
    }
    std::fs::write(src.join("mutant.rs"), include_str!("runtime.rs").replacen("PLACES]", &format!("{next}]"), 1).replacen("; PLACES]", &format!("; {next}]"), 1)).expect("written");
    let lib = src.join("lib.rs");
    let text = std::fs::read_to_string(&lib).expect("lib.rs");
    std::fs::write(&lib, format!("{text}\n#[allow(warnings)]\npub mod mutant;\n")).expect("written");
    std::fs::write(table, out).expect("written");
    println!("{} changes", next - 1);
}

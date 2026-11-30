//! Recursive-descent parser with precedence climbing for expressions.

use crate::ast::*;
use crate::lexer::{Tok, Token};
use crate::{err, Result, Span};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

pub struct Parser<'a> {
    toks: &'a [Token],
    pos: usize,
    next_id: &'a mut NodeId,
}

const FORMAT_MACROS: &[&str] = &[
    "println",
    "print",
    "eprintln",
    "eprint",
    "format",
    "panic",
    "unreachable",
    "assert",
    "assert_eq",
    "assert_ne",
    "todo",
    "unimplemented",
];

impl<'a> Parser<'a> {
    pub fn new(toks: &'a [Token], next_id: &'a mut NodeId) -> Self {
        Parser {
            toks,
            pos: 0,
            next_id,
        }
    }

    fn id(&mut self) -> NodeId {
        *self.next_id += 1;
        *self.next_id
    }

    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }

    fn peek_at(&self, k: usize) -> &Tok {
        &self.toks[(self.pos + k).min(self.toks.len() - 1)].tok
    }

    fn span(&self) -> Span {
        self.toks[self.pos].span
    }

    fn bump(&mut self) -> Tok {
        let t = self.toks[self.pos].tok.clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }

    fn is(&self, p: &str) -> bool {
        matches!(self.peek(), Tok::Punct(q) if *q == p)
    }

    fn is_kw(&self, k: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s) if s == k)
    }

    fn eat(&mut self, p: &str) -> bool {
        if self.is(p) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn eat_kw(&mut self, k: &str) -> bool {
        if self.is_kw(k) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, p: &str) -> Result<()> {
        if self.eat(p) {
            Ok(())
        } else {
            Err(err(
                self.span(),
                &format!("expected `{p}`, found {}", self.describe()),
            ))
        }
    }

    /// Splits `>>` / `>=` / `>>=` when closing generic argument lists.
    fn expect_gt(&mut self) -> Result<()> {
        let t = self.toks[self.pos].clone();
        match t.tok {
            Tok::Punct(">") => {
                self.bump();
                Ok(())
            }
            Tok::Punct(">>") => {
                self.replace(">");
                Ok(())
            }
            Tok::Punct(">=") => {
                self.replace("=");
                Ok(())
            }
            Tok::Punct(">>=") => {
                self.replace(">=");
                Ok(())
            }
            _ => Err(err(
                self.span(),
                &format!("expected `>`, found {}", self.describe()),
            )),
        }
    }

    fn replace(&mut self, rest: &'static str) {
        // Tokens are borrowed immutably; emulate splitting by tracking a
        // pending token in a side buffer is overkill: copy the slice.
        let mut owned: Vec<Token> = self.toks.to_vec();
        owned[self.pos].tok = Tok::Punct(rest);
        let leaked: &'a [Token] = Box::leak(owned.into_boxed_slice());
        self.toks = leaked;
    }

    fn describe(&self) -> String {
        match self.peek() {
            Tok::Ident(s) => format!("`{s}`"),
            Tok::Punct(p) => format!("`{p}`"),
            Tok::Int(v, _) => format!("`{v}`"),
            Tok::Str(_) => "a string".to_string(),
            Tok::Char(_) | Tok::Byte(_) => "a character".to_string(),
            Tok::Lifetime(l) => format!("`'{l}`"),
            Tok::Eof => "end of file".to_string(),
        }
    }

    fn ident(&mut self) -> Result<String> {
        match self.bump() {
            Tok::Ident(s) => Ok(s),
            _ => {
                self.pos -= 1;
                Err(err(
                    self.span(),
                    &format!("expected identifier, found {}", self.describe()),
                ))
            }
        }
    }

    // ------------------------------------------------------------------
    // Items

    pub fn file(&mut self) -> Result<Vec<Item>> {
        let mut items = Vec::new();
        while !matches!(self.peek(), Tok::Eof) {
            if let Some(it) = self.item()? {
                items.push(it);
            }
        }
        Ok(items)
    }

    fn skip_attrs(&mut self) -> Result<()> {
        while self.is("#") {
            self.bump();
            self.eat("!");
            self.expect("[")?;
            let mut depth = 1;
            while depth > 0 {
                match self.bump() {
                    Tok::Punct("[") => depth += 1,
                    Tok::Punct("]") => depth -= 1,
                    Tok::Eof => return Err(err(self.span(), "unterminated attribute")),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn skip_vis(&mut self) {
        if self.eat_kw("pub") && self.is("(") {
            while !self.eat(")") {
                self.bump();
            }
        }
    }

    fn generics(&mut self) -> Result<Vec<String>> {
        let mut g = Vec::new();
        if !self.eat("<") {
            return Ok(g);
        }
        loop {
            if self.is(">") || self.is(">>") {
                break;
            }
            match self.peek().clone() {
                Tok::Lifetime(_) => {
                    self.bump();
                    if self.eat(":") {
                        while matches!(self.peek(), Tok::Lifetime(_)) || self.is("+") {
                            self.bump();
                        }
                    }
                }
                Tok::Ident(_) => {
                    self.eat_kw("const");
                    let name = self.ident()?;
                    if self.eat(":") {
                        self.bounds()?;
                    }
                    g.push(name);
                }
                _ => return Err(err(self.span(), "bad generic parameter")),
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect_gt()?;
        Ok(g)
    }

    /// Trait bounds: `A + B<C> + 'a` (ignored).
    fn bounds(&mut self) -> Result<()> {
        loop {
            if matches!(self.peek(), Tok::Lifetime(_)) {
                self.bump();
            } else {
                self.eat("?");
                self.type_expr()?;
            }
            if !self.eat("+") {
                return Ok(());
            }
        }
    }

    fn where_clause(&mut self) -> Result<()> {
        if !self.eat_kw("where") {
            return Ok(());
        }
        while !self.is("{") && !self.is(";") {
            if matches!(self.peek(), Tok::Lifetime(_)) {
                self.bump();
            } else {
                self.type_expr()?;
            }
            self.expect(":")?;
            self.bounds()?;
            if !self.eat(",") {
                break;
            }
        }
        Ok(())
    }

    fn item(&mut self) -> Result<Option<Item>> {
        self.skip_attrs()?;
        if self.eat(";") {
            return Ok(None);
        }
        self.skip_vis();
        let span = self.span();
        if self.is_kw("fn")
            || (self.is_kw("const") && matches!(self.peek_at(1), Tok::Ident(s) if s == "fn"))
            || self.is_kw("unsafe") && matches!(self.peek_at(1), Tok::Ident(s) if s == "fn")
        {
            self.eat_kw("const");
            self.eat_kw("unsafe");
            return Ok(Some(Item::Fn(self.fn_def(false)?)));
        }
        if self.eat_kw("extern") {
            if matches!(self.peek(), Tok::Str(_)) {
                self.bump();
            }
            if self.is_kw("crate") {
                while !self.eat(";") {
                    self.bump();
                }
                return Ok(None);
            }
            return Ok(Some(Item::Fn(self.fn_def(false)?)));
        }
        if self.eat_kw("struct") {
            let name = self.ident()?;
            let generics = self.generics()?;
            self.where_clause()?;
            let fields = if self.eat(";") {
                Fields::Unit
            } else if self.is("(") {
                let f = self.tuple_fields()?;
                self.where_clause()?;
                self.expect(";")?;
                f
            } else {
                self.named_fields()?
            };
            return Ok(Some(Item::Struct(StructDef {
                name,
                generics,
                fields,
            })));
        }
        if self.eat_kw("enum") {
            let name = self.ident()?;
            let generics = self.generics()?;
            self.where_clause()?;
            self.expect("{")?;
            let mut variants = Vec::new();
            while !self.eat("}") {
                self.skip_attrs()?;
                let vname = self.ident()?;
                let fields = if self.is("(") {
                    self.tuple_fields()?
                } else if self.is("{") {
                    self.named_fields()?
                } else {
                    Fields::Unit
                };
                let discriminant = if self.eat("=") {
                    Some(self.expr()?)
                } else {
                    None
                };
                variants.push(Variant {
                    name: vname,
                    fields,
                    discriminant,
                });
                if !self.eat(",") {
                    self.expect("}")?;
                    break;
                }
            }
            return Ok(Some(Item::Enum(EnumDef {
                name,
                generics,
                variants,
            })));
        }
        if self.eat_kw("impl") {
            let generics = self.generics()?;
            let first = self.type_expr()?;
            let (trait_name, self_ty) = if self.eat_kw("for") {
                let t = match first {
                    TypeExpr::Path(p) => p,
                    _ => return Err(err(span, "expected a trait name")),
                };
                (Some(t), self.type_expr()?)
            } else {
                (None, first)
            };
            self.where_clause()?;
            self.expect("{")?;
            let mut fns = Vec::new();
            let mut consts = Vec::new();
            while !self.eat("}") {
                self.skip_attrs()?;
                self.skip_vis();
                if self.eat_kw("type") {
                    while !self.eat(";") {
                        self.bump();
                    }
                    continue;
                }
                if self.is_kw("const") && !matches!(self.peek_at(1), Tok::Ident(s) if s == "fn") {
                    self.bump();
                    let n = self.ident()?;
                    self.expect(":")?;
                    let t = self.type_expr()?;
                    self.expect("=")?;
                    let e = self.expr()?;
                    self.expect(";")?;
                    consts.push((n, t, e));
                    continue;
                }
                self.eat_kw("const");
                self.eat_kw("unsafe");
                fns.push(self.fn_def(true)?);
            }
            return Ok(Some(Item::Impl(ImplDef {
                generics,
                trait_name,
                self_ty,
                fns,
                consts,
            })));
        }
        if self.eat_kw("trait") {
            let name = self.ident()?;
            self.generics()?;
            if self.eat(":") {
                self.bounds()?;
            }
            self.where_clause()?;
            self.expect("{")?;
            let mut depth = 1;
            while depth > 0 {
                match self.bump() {
                    Tok::Punct("{") => depth += 1,
                    Tok::Punct("}") => depth -= 1,
                    Tok::Eof => return Err(err(span, "unterminated trait")),
                    _ => {}
                }
            }
            return Ok(Some(Item::Trait(name)));
        }
        if self.is_kw("const") || self.is_kw("static") {
            let is_static = self.is_kw("static");
            self.bump();
            let mutable = self.eat_kw("mut");
            let name = self.ident()?;
            self.expect(":")?;
            let ty = self.type_expr()?;
            self.expect("=")?;
            let e = self.expr()?;
            self.expect(";")?;
            return Ok(Some(if is_static {
                Item::Static(name, mutable, ty, e)
            } else {
                Item::Const(name, ty, e)
            }));
        }
        if self.eat_kw("mod") {
            let name = self.ident()?;
            if self.eat(";") {
                return Ok(Some(Item::ModFile(name, span)));
            }
            self.expect("{")?;
            let mut items = Vec::new();
            while !self.eat("}") {
                self.skip_attrs()?;
                if let Some(it) = self.item()? {
                    items.push(it);
                }
            }
            return Ok(Some(Item::Mod(name, items)));
        }
        if self.eat_kw("use") {
            let mut out = Vec::new();
            self.use_tree(Vec::new(), &mut out)?;
            self.expect(";")?;
            // Return multiple uses by nesting them in an anonymous module
            // marker: callers flatten `Mod("", ..)`.
            return Ok(Some(Item::Mod(String::new(), out)));
        }
        if self.eat_kw("type") {
            return Err(err(span, "type aliases are not supported"));
        }
        Err(err(
            span,
            &format!("expected an item, found {}", self.describe()),
        ))
    }

    fn use_tree(&mut self, prefix: Vec<String>, out: &mut Vec<Item>) -> Result<()> {
        let mut path = prefix;
        self.eat("::");
        loop {
            if self.eat("*") {
                out.push(Item::UseGlob(path));
                return Ok(());
            }
            if self.eat("{") {
                while !self.eat("}") {
                    self.use_tree(path.clone(), out)?;
                    if !self.eat(",") {
                        self.expect("}")?;
                        break;
                    }
                }
                return Ok(());
            }
            let seg = self.ident()?;
            path.push(seg);
            if !self.eat("::") {
                break;
            }
        }
        let alias = if self.eat_kw("as") {
            self.ident()?
        } else {
            let last = path.last().cloned().unwrap_or_default();
            if last == "self" {
                path.pop();
                path.last().cloned().unwrap_or_default()
            } else {
                last
            }
        };
        if path.last().map(|s| s.as_str()) == Some("self") {
            path.pop();
        }
        out.push(Item::Use(path, alias));
        Ok(())
    }

    fn tuple_fields(&mut self) -> Result<Fields> {
        self.expect("(")?;
        let mut v = Vec::new();
        while !self.eat(")") {
            self.skip_attrs()?;
            self.skip_vis();
            v.push(self.type_expr()?);
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok(Fields::Tuple(v))
    }

    fn named_fields(&mut self) -> Result<Fields> {
        self.expect("{")?;
        let mut v = Vec::new();
        while !self.eat("}") {
            self.skip_attrs()?;
            self.skip_vis();
            let n = self.ident()?;
            self.expect(":")?;
            let t = self.type_expr()?;
            v.push((n, t));
            if !self.eat(",") {
                self.expect("}")?;
                break;
            }
        }
        Ok(Fields::Named(v))
    }

    fn fn_def(&mut self, in_impl: bool) -> Result<FnDef> {
        let span = self.span();
        if !self.eat_kw("fn") {
            return Err(err(span, "expected `fn`"));
        }
        let name = self.ident()?;
        let generics = self.generics()?;
        self.expect("(")?;
        let mut self_kind = None;
        let mut params = Vec::new();
        if in_impl {
            // self, mut self, &self, &mut self, &'a self, self: Type
            let save = self.pos;
            let mut kind = None;
            if self.is("&") {
                self.bump();
                if matches!(self.peek(), Tok::Lifetime(_)) {
                    self.bump();
                }
                let m = self.eat_kw("mut");
                if self.eat_kw("self") {
                    kind = Some(if m { SelfKind::RefMut } else { SelfKind::Ref });
                }
            } else {
                self.eat_kw("mut");
                if self.eat_kw("self") {
                    kind = Some(SelfKind::Value);
                    if self.eat(":") {
                        self.type_expr()?;
                    }
                }
            }
            if kind.is_some() {
                self_kind = kind;
                if !self.eat(",") && !self.is(")") {
                    return Err(err(self.span(), "expected `,` after self"));
                }
            } else {
                self.pos = save;
            }
        }
        while !self.eat(")") {
            self.skip_attrs()?;
            let pat = self.pattern()?;
            self.expect(":")?;
            let ty = self.type_expr()?;
            params.push(Param { pat, ty });
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        let ret = if self.eat("->") {
            Some(self.type_expr()?)
        } else {
            None
        };
        self.where_clause()?;
        let body = if self.eat(";") {
            None
        } else {
            Some(self.block()?)
        };
        Ok(FnDef {
            name,
            generics,
            self_kind,
            params,
            ret,
            body,
            span,
        })
    }

    // ------------------------------------------------------------------
    // Types and paths

    pub fn type_expr(&mut self) -> Result<TypeExpr> {
        let span = self.span();
        if self.eat("&") || self.is("&&") {
            if self.is("&&") {
                // `&&T`
                self.bump();
                if matches!(self.peek(), Tok::Lifetime(_)) {
                    self.bump();
                }
                let m = self.eat_kw("mut");
                let inner = self.type_expr()?;
                return Ok(TypeExpr::Ref(
                    false,
                    Box::new(TypeExpr::Ref(m, Box::new(inner))),
                ));
            }
            if matches!(self.peek(), Tok::Lifetime(_)) {
                self.bump();
            }
            let m = self.eat_kw("mut");
            return Ok(TypeExpr::Ref(m, Box::new(self.type_expr()?)));
        }
        if self.eat("*") {
            let m = if self.eat_kw("mut") {
                true
            } else {
                self.eat_kw("const");
                false
            };
            return Ok(TypeExpr::Ptr(m, Box::new(self.type_expr()?)));
        }
        if self.eat("[") {
            let inner = self.type_expr()?;
            if self.eat(";") {
                let n = self.expr()?;
                self.expect("]")?;
                return Ok(TypeExpr::Array(Box::new(inner), Box::new(n)));
            }
            self.expect("]")?;
            return Ok(TypeExpr::Slice(Box::new(inner)));
        }
        if self.eat("(") {
            let mut v = Vec::new();
            while !self.eat(")") {
                v.push(self.type_expr()?);
                if !self.eat(",") {
                    self.expect(")")?;
                    if v.len() == 1 {
                        return Ok(v.pop().unwrap());
                    }
                    break;
                }
            }
            return Ok(TypeExpr::Tuple(v));
        }
        if self.eat("!") {
            return Ok(TypeExpr::Never);
        }
        if self.is_kw("_") {
            self.bump();
            return Ok(TypeExpr::Infer);
        }
        if self.eat_kw("dyn") || self.eat_kw("impl") {
            return Err(err(span, "`dyn`/`impl` types are not supported"));
        }
        Ok(TypeExpr::Path(self.path(true)?))
    }

    /// A path; `in_type` allows `Foo<T>` without the turbofish.
    fn path(&mut self, in_type: bool) -> Result<Path> {
        let span = self.span();
        let mut segs = Vec::new();
        self.eat("::");
        loop {
            let name = self.ident()?;
            let mut generics = Vec::new();
            let turbofish = self.is("::") && matches!(self.peek_at(1), Tok::Punct("<"));
            if (in_type && self.is("<")) || turbofish {
                if turbofish {
                    self.bump();
                }
                self.bump();
                while !self.is(">") && !self.is(">>") && !self.is(">=") && !self.is(">>=") {
                    if matches!(self.peek(), Tok::Lifetime(_)) {
                        self.bump();
                    } else {
                        generics.push(self.type_expr()?);
                    }
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect_gt()?;
            }
            segs.push(PathSeg { name, generics });
            if self.is("::") && matches!(self.peek_at(1), Tok::Ident(_)) {
                self.bump();
                continue;
            }
            break;
        }
        Ok(Path { segs, span })
    }

    // ------------------------------------------------------------------
    // Patterns

    pub fn pattern(&mut self) -> Result<Pat> {
        self.eat("|");
        let first = self.pattern1()?;
        if !self.is("|") {
            return Ok(first);
        }
        let span = first.span;
        let mut alts = vec![first];
        while self.eat("|") {
            alts.push(self.pattern1()?);
        }
        Ok(Pat {
            id: self.id(),
            span,
            kind: PatKind::Or(alts),
        })
    }

    fn mk_pat(&mut self, span: Span, kind: PatKind) -> Pat {
        Pat {
            id: self.id(),
            span,
            kind,
        }
    }

    fn pattern1(&mut self) -> Result<Pat> {
        let span = self.span();
        if self.eat("&") {
            self.eat_kw("mut");
            let p = self.pattern1()?;
            return Ok(self.mk_pat(span, PatKind::Ref(Box::new(p))));
        }
        if self.eat("..") {
            return Ok(self.mk_pat(span, PatKind::Rest));
        }
        if self.eat("(") {
            let mut v = Vec::new();
            while !self.eat(")") {
                v.push(self.pattern()?);
                if !self.eat(",") {
                    self.expect(")")?;
                    if v.len() == 1 && !matches!(v[0].kind, PatKind::Rest) {
                        return Ok(v.pop().unwrap());
                    }
                    break;
                }
            }
            return Ok(self.mk_pat(span, PatKind::Tuple(v)));
        }
        if self.is_kw("_") {
            self.bump();
            return Ok(self.mk_pat(span, PatKind::Wild));
        }
        // literals (possibly a range)
        let lit_start = matches!(
            self.peek(),
            Tok::Int(..) | Tok::Char(_) | Tok::Byte(_) | Tok::Str(_)
        ) || self.is("-")
            || self.is_kw("true")
            || self.is_kw("false");
        if lit_start {
            let lo = self.lit_expr()?;
            if self.eat("..=") || self.eat("...") {
                let hi = self.lit_or_path_expr()?;
                return Ok(self.mk_pat(span, PatKind::Range(Box::new(lo), Box::new(hi))));
            }
            return Ok(self.mk_pat(span, PatKind::Lit(Box::new(lo))));
        }
        if self.is_kw("ref") || self.is_kw("mut") {
            let by_ref = self.eat_kw("ref");
            let mutable = self.eat_kw("mut");
            let name = self.ident()?;
            let sub = if self.eat("@") {
                Some(Box::new(self.pattern1()?))
            } else {
                None
            };
            return Ok(self.mk_pat(
                span,
                PatKind::Bind {
                    name,
                    mutable,
                    by_ref,
                    sub,
                },
            ));
        }
        let path = self.path(false)?;
        if self.is("..=") || self.is("...") {
            // range pattern with a path bound: `i32::MIN..=0`
            self.bump();
            let lo = self.mk(span, ExprKind::Path(path));
            let hi = self.lit_or_path_expr()?;
            return Ok(self.mk_pat(span, PatKind::Range(Box::new(lo), Box::new(hi))));
        }
        if self.is("(") {
            self.bump();
            let mut v = Vec::new();
            while !self.eat(")") {
                v.push(self.pattern()?);
                if !self.eat(",") {
                    self.expect(")")?;
                    break;
                }
            }
            return Ok(self.mk_pat(span, PatKind::TupleStruct(path, v)));
        }
        if self.is("{") {
            self.bump();
            let mut v = Vec::new();
            while !self.eat("}") {
                if self.eat("..") {
                    self.expect("}")?;
                    break;
                }
                let s = self.span();
                let by_ref = self.eat_kw("ref");
                let mutable = self.eat_kw("mut");
                let fname = self.ident()?;
                let p = if self.eat(":") {
                    self.pattern()?
                } else {
                    self.mk_pat(
                        s,
                        PatKind::Bind {
                            name: fname.clone(),
                            mutable,
                            by_ref,
                            sub: None,
                        },
                    )
                };
                v.push((fname, p));
                if !self.eat(",") {
                    self.expect("}")?;
                    break;
                }
            }
            return Ok(self.mk_pat(span, PatKind::Struct(path, v)));
        }
        if path.is_single() {
            let name = path.segs[0].name.clone();
            if self.eat("@") {
                let sub = self.pattern1()?;
                return Ok(self.mk_pat(
                    span,
                    PatKind::Bind {
                        name,
                        mutable: false,
                        by_ref: false,
                        sub: Some(Box::new(sub)),
                    },
                ));
            }
            // An uppercase single identifier may be a unit variant or a
            // constant; the checker decides.
            return Ok(self.mk_pat(
                span,
                PatKind::Bind {
                    name,
                    mutable: false,
                    by_ref: false,
                    sub: None,
                },
            ));
        }
        Ok(self.mk_pat(span, PatKind::Path(path)))
    }

    fn lit_or_path_expr(&mut self) -> Result<Expr> {
        if matches!(self.peek(), Tok::Ident(s) if s != "true" && s != "false") {
            let span = self.span();
            let p = self.path(false)?;
            return Ok(self.mk(span, ExprKind::Path(p)));
        }
        self.lit_expr()
    }

    fn lit_expr(&mut self) -> Result<Expr> {
        let span = self.span();
        let neg = self.eat("-");
        let kind = match self.bump() {
            Tok::Int(v, s) => ExprKind::Int(v, s),
            Tok::Char(c) => ExprKind::Char(c),
            Tok::Byte(b) => ExprKind::Byte(b),
            Tok::Str(s) => ExprKind::Str(s),
            Tok::Ident(s) if s == "true" => ExprKind::Bool(true),
            Tok::Ident(s) if s == "false" => ExprKind::Bool(false),
            _ => return Err(err(span, "expected a literal")),
        };
        let e = self.mk(span, kind);
        Ok(if neg {
            self.mk(span, ExprKind::Unary(UnOp::Neg, Box::new(e)))
        } else {
            e
        })
    }

    // ------------------------------------------------------------------
    // Blocks and statements

    fn mk(&mut self, span: Span, kind: ExprKind) -> Expr {
        Expr {
            id: self.id(),
            span,
            kind,
        }
    }

    pub fn block(&mut self) -> Result<Block> {
        let span = self.span();
        self.expect("{")?;
        let mut stmts = Vec::new();
        let mut tail = None;
        loop {
            self.skip_attrs()?;
            if self.eat("}") {
                break;
            }
            if self.eat(";") {
                continue;
            }
            if self.eat_kw("let") {
                let pat = self.pattern()?;
                let ty = if self.eat(":") {
                    Some(self.type_expr()?)
                } else {
                    None
                };
                let init = if self.eat("=") {
                    Some(self.expr()?)
                } else {
                    None
                };
                if self.is_kw("else") {
                    return Err(err(self.span(), "`let ... else` is not supported"));
                }
                self.expect(";")?;
                stmts.push(Stmt::Let(pat, ty, init));
                continue;
            }
            let is_item = self.is_kw("fn")
                || self.is_kw("struct")
                || self.is_kw("enum")
                || self.is_kw("impl")
                || self.is_kw("use")
                || self.is_kw("mod")
                || (self.is_kw("const")
                    && matches!(self.peek_at(1), Tok::Ident(_))
                    && !matches!(self.peek_at(1), Tok::Ident(s) if s == "fn"))
                || self.is_kw("static");
            if is_item {
                if let Some(it) = self.item()? {
                    stmts.push(Stmt::Item(Box::new(it)));
                }
                continue;
            }
            let e = self.expr_stmt()?;
            if self.eat(";") {
                stmts.push(Stmt::Expr(e));
            } else if self.is("}") {
                tail = Some(Box::new(e));
            } else if ends_with_block(&e) {
                stmts.push(Stmt::Expr(e));
            } else {
                return Err(err(
                    self.span(),
                    &format!("expected `;`, found {}", self.describe()),
                ));
            }
        }
        Ok(Block { stmts, tail, span })
    }

    /// Expression statement: block-like expressions end the statement.
    fn expr_stmt(&mut self) -> Result<Expr> {
        let block_like = self.is_kw("if")
            || self.is_kw("match")
            || self.is_kw("while")
            || self.is_kw("loop")
            || self.is_kw("for")
            || self.is("{")
            || self.is_kw("unsafe")
            || matches!(self.peek(), Tok::Lifetime(_));
        if block_like {
            let e = self.primary(false)?;
            if self.is(".") || self.is("?") {
                // `match x {..}.method()` — continue as an expression
                let e = self.postfix(e)?;
                return self.binary_rest(e, 0, false);
            }
            return Ok(e);
        }
        self.expr()
    }

    // ------------------------------------------------------------------
    // Expressions

    pub fn expr(&mut self) -> Result<Expr> {
        self.expr_ns(false)
    }

    /// `ns`: no struct literals (in `if`, `while`, `match` heads).
    fn expr_ns(&mut self, ns: bool) -> Result<Expr> {
        let span = self.span();
        // prefix range `..b`
        if self.is("..") || self.is("..=") {
            let incl = self.is("..=");
            self.bump();
            let hi = if self.starts_expr() {
                Some(Box::new(self.binary(2, ns)?))
            } else {
                None
            };
            return Ok(self.mk(span, ExprKind::Range(None, hi, incl)));
        }
        let lhs = self.unary(ns)?;
        let lhs = self.binary_rest(lhs, 0, ns)?;
        self.assign_rest(lhs, ns)
    }

    fn starts_expr(&self) -> bool {
        !matches!(
            self.peek(),
            Tok::Punct(")" | "]" | "}" | "," | ";" | "=>") | Tok::Eof
        ) && !(self.is("{"))
    }

    fn assign_rest(&mut self, lhs: Expr, ns: bool) -> Result<Expr> {
        let span = lhs.span;
        if self.eat("=") {
            let rhs = self.expr_ns(ns)?;
            return Ok(self.mk(span, ExprKind::Assign(Box::new(lhs), Box::new(rhs))));
        }
        let ops = [
            ("+=", BinOp::Add),
            ("-=", BinOp::Sub),
            ("*=", BinOp::Mul),
            ("/=", BinOp::Div),
            ("%=", BinOp::Rem),
            ("&=", BinOp::BitAnd),
            ("|=", BinOp::BitOr),
            ("^=", BinOp::BitXor),
            ("<<=", BinOp::Shl),
            (">>=", BinOp::Shr),
        ];
        for (p, op) in ops {
            if self.eat(p) {
                let rhs = self.expr_ns(ns)?;
                return Ok(self.mk(span, ExprKind::AssignOp(op, Box::new(lhs), Box::new(rhs))));
            }
        }
        Ok(lhs)
    }

    fn binop(&self) -> Option<(u8, BinOp)> {
        let Tok::Punct(p) = self.peek() else {
            return None;
        };
        Some(match *p {
            "||" => (3, BinOp::Or),
            "&&" => (4, BinOp::And),
            "==" => (5, BinOp::Eq),
            "!=" => (5, BinOp::Ne),
            "<" => (5, BinOp::Lt),
            "<=" => (5, BinOp::Le),
            ">" => (5, BinOp::Gt),
            ">=" => (5, BinOp::Ge),
            "|" => (6, BinOp::BitOr),
            "^" => (7, BinOp::BitXor),
            "&" => (8, BinOp::BitAnd),
            "<<" => (9, BinOp::Shl),
            ">>" => (9, BinOp::Shr),
            "+" => (10, BinOp::Add),
            "-" => (10, BinOp::Sub),
            "*" => (11, BinOp::Mul),
            "/" => (11, BinOp::Div),
            "%" => (11, BinOp::Rem),
            _ => return None,
        })
    }

    fn binary(&mut self, min: u8, ns: bool) -> Result<Expr> {
        let lhs = self.unary(ns)?;
        self.binary_rest(lhs, min, ns)
    }

    fn binary_rest(&mut self, mut lhs: Expr, min: u8, ns: bool) -> Result<Expr> {
        loop {
            // range: lowest precedence among binary-like operators (2)
            if (self.is("..") || self.is("..=")) && min <= 2 {
                let span = lhs.span;
                let incl = self.is("..=");
                self.bump();
                let hi = if self.starts_expr() && !(ns && self.is("{")) {
                    Some(Box::new(self.binary(3, ns)?))
                } else {
                    None
                };
                lhs = self.mk(span, ExprKind::Range(Some(Box::new(lhs)), hi, incl));
                continue;
            }
            if self.is_kw("as") && min <= 12 {
                self.bump();
                let t = self.type_expr()?;
                let span = lhs.span;
                lhs = self.mk(span, ExprKind::Cast(Box::new(lhs), t));
                continue;
            }
            let Some((prec, op)) = self.binop() else {
                break;
            };
            if prec < min.max(1) {
                break;
            }
            self.bump();
            let rhs = self.binary(prec + 1, ns)?;
            let span = lhs.span;
            lhs = self.mk(span, ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)));
        }
        Ok(lhs)
    }

    fn unary(&mut self, ns: bool) -> Result<Expr> {
        let span = self.span();
        if self.eat("-") {
            let e = self.unary(ns)?;
            return Ok(self.mk(span, ExprKind::Unary(UnOp::Neg, Box::new(e))));
        }
        if self.eat("!") {
            let e = self.unary(ns)?;
            return Ok(self.mk(span, ExprKind::Unary(UnOp::Not, Box::new(e))));
        }
        if self.eat("*") {
            let e = self.unary(ns)?;
            return Ok(self.mk(span, ExprKind::Deref(Box::new(e))));
        }
        if self.is("&&") {
            self.bump();
            let m = self.eat_kw("mut");
            let e = self.unary(ns)?;
            let inner = self.mk(span, ExprKind::Ref(m, Box::new(e)));
            return Ok(self.mk(span, ExprKind::Ref(false, Box::new(inner))));
        }
        if self.eat("&") {
            let m = self.eat_kw("mut");
            let e = self.unary(ns)?;
            return Ok(self.mk(span, ExprKind::Ref(m, Box::new(e))));
        }
        let p = self.primary(ns)?;
        self.postfix(p)
    }

    fn postfix(&mut self, mut e: Expr) -> Result<Expr> {
        loop {
            let span = e.span;
            if self.eat("?") {
                e = self.mk(span, ExprKind::Try(Box::new(e)));
            } else if self.is("(") {
                let args = self.call_args()?;
                e = self.mk(span, ExprKind::Call(Box::new(e), args));
            } else if self.eat("[") {
                let i = self.expr()?;
                self.expect("]")?;
                e = self.mk(span, ExprKind::Index(Box::new(e), Box::new(i)));
            } else if self.eat(".") {
                match self.bump() {
                    Tok::Int(n, _) => {
                        e = self.mk(span, ExprKind::Field(Box::new(e), n.to_string()));
                    }
                    Tok::Ident(name) => {
                        let mut generics = Vec::new();
                        if self.is("::") {
                            self.bump();
                            self.expect("<")?;
                            while !self.is(">") {
                                generics.push(self.type_expr()?);
                                if !self.eat(",") {
                                    break;
                                }
                            }
                            self.expect_gt()?;
                        }
                        if self.is("(") {
                            let args = self.call_args()?;
                            e = self.mk(
                                span,
                                ExprKind::MethodCall(Box::new(e), PathSeg { name, generics }, args),
                            );
                        } else {
                            if name == "await" {
                                return Err(err(span, "`await` is not supported"));
                            }
                            e = self.mk(span, ExprKind::Field(Box::new(e), name));
                        }
                    }
                    _ => return Err(err(self.span(), "expected a field or method name")),
                }
            } else {
                return Ok(e);
            }
        }
    }

    fn call_args(&mut self) -> Result<Vec<Expr>> {
        self.expect("(")?;
        let mut v = Vec::new();
        while !self.eat(")") {
            v.push(self.expr()?);
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok(v)
    }

    fn label(&mut self) -> Option<String> {
        if let Tok::Lifetime(l) = self.peek().clone() {
            self.bump();
            self.eat(":");
            Some(l)
        } else {
            None
        }
    }

    fn primary(&mut self, ns: bool) -> Result<Expr> {
        let span = self.span();
        match self.peek().clone() {
            Tok::Int(..) | Tok::Char(_) | Tok::Byte(_) | Tok::Str(_) => return self.lit_expr(),
            Tok::Lifetime(_) => {
                let l = self.label();
                return self.loop_expr(l);
            }
            Tok::Punct("(") => {
                self.bump();
                let mut v = Vec::new();
                let mut trailing = false;
                while !self.eat(")") {
                    v.push(self.expr()?);
                    trailing = false;
                    if !self.eat(",") {
                        self.expect(")")?;
                        break;
                    }
                    trailing = true;
                }
                if v.len() == 1 && !trailing {
                    return Ok(v.pop().unwrap());
                }
                return Ok(self.mk(span, ExprKind::Tuple(v)));
            }
            Tok::Punct("[") => {
                self.bump();
                if self.eat("]") {
                    return Ok(self.mk(span, ExprKind::Array(Vec::new())));
                }
                let first = self.expr()?;
                if self.eat(";") {
                    let n = self.expr()?;
                    self.expect("]")?;
                    return Ok(self.mk(span, ExprKind::ArrayRepeat(Box::new(first), Box::new(n))));
                }
                let mut v = vec![first];
                while self.eat(",") {
                    if self.is("]") {
                        break;
                    }
                    v.push(self.expr()?);
                }
                self.expect("]")?;
                return Ok(self.mk(span, ExprKind::Array(v)));
            }
            Tok::Punct("{") => {
                let b = self.block()?;
                return Ok(self.mk(span, ExprKind::Block(b)));
            }
            Tok::Punct("|") | Tok::Punct("||") => {
                return Err(err(span, "closures are not supported"));
            }
            Tok::Ident(kw) => match kw.as_str() {
                "true" | "false" => return self.lit_expr(),
                "if" => return self.if_expr(),
                "match" => {
                    self.bump();
                    let scrut = self.expr_ns(true)?;
                    self.expect("{")?;
                    let mut arms = Vec::new();
                    while !self.eat("}") {
                        self.skip_attrs()?;
                        let pat = self.pattern()?;
                        let guard = if self.eat_kw("if") {
                            Some(self.expr()?)
                        } else {
                            None
                        };
                        self.expect("=>")?;
                        let body = self.expr_stmt()?;
                        let blocky = ends_with_block(&body);
                        arms.push(Arm { pat, guard, body });
                        if !self.eat(",") && !blocky {
                            self.expect("}")?;
                            break;
                        }
                    }
                    return Ok(self.mk(span, ExprKind::Match(Box::new(scrut), arms)));
                }
                "while" | "loop" | "for" => return self.loop_expr(None),
                "unsafe" => {
                    self.bump();
                    let b = self.block()?;
                    return Ok(self.mk(span, ExprKind::Block(b)));
                }
                "return" => {
                    self.bump();
                    let v = if self.starts_expr() {
                        Some(Box::new(self.expr()?))
                    } else {
                        None
                    };
                    return Ok(self.mk(span, ExprKind::Return(v)));
                }
                "break" => {
                    self.bump();
                    let l = match self.peek().clone() {
                        Tok::Lifetime(l) => {
                            self.bump();
                            Some(l)
                        }
                        _ => None,
                    };
                    let v = if self.starts_expr() {
                        Some(Box::new(self.expr()?))
                    } else {
                        None
                    };
                    return Ok(self.mk(span, ExprKind::Break(l, v)));
                }
                "continue" => {
                    self.bump();
                    let l = match self.peek().clone() {
                        Tok::Lifetime(l) => {
                            self.bump();
                            Some(l)
                        }
                        _ => None,
                    };
                    return Ok(self.mk(span, ExprKind::Continue(l)));
                }
                "move" => return Err(err(span, "closures are not supported")),
                _ => {}
            },
            _ => {
                return Err(err(
                    span,
                    &format!("expected an expression, found {}", self.describe()),
                ))
            }
        }
        // path, struct literal, macro
        let path = self.path(false)?;
        if self.is("!") && path.is_single() {
            self.bump();
            return self.macro_call(path.segs[0].name.clone(), span);
        }
        if self.is("{") && !ns && is_struct_lit_start(self) {
            self.bump();
            let mut fields = Vec::new();
            let mut base = None;
            while !self.eat("}") {
                if self.eat("..") {
                    base = Some(Box::new(self.expr()?));
                    self.expect("}")?;
                    break;
                }
                let fspan = self.span();
                let name = match self.bump() {
                    Tok::Ident(s) => s,
                    Tok::Int(n, _) => n.to_string(),
                    _ => return Err(err(fspan, "expected a field name")),
                };
                let val = if self.eat(":") {
                    self.expr()?
                } else {
                    let p = Path {
                        segs: vec![PathSeg {
                            name: name.clone(),
                            generics: Vec::new(),
                        }],
                        span: fspan,
                    };
                    self.mk(fspan, ExprKind::Path(p))
                };
                fields.push((name, val));
                if !self.eat(",") {
                    self.expect("}")?;
                    break;
                }
            }
            return Ok(self.mk(span, ExprKind::Struct(path, fields, base)));
        }
        Ok(self.mk(span, ExprKind::Path(path)))
    }

    fn if_expr(&mut self) -> Result<Expr> {
        let span = self.span();
        self.bump(); // if
        if self.eat_kw("let") {
            let pat = self.pattern()?;
            self.expect("=")?;
            let scrut = self.expr_ns(true)?;
            let then = self.block()?;
            let els = self.else_part()?;
            return Ok(self.mk(span, ExprKind::IfLet(pat, Box::new(scrut), then, els)));
        }
        let cond = self.expr_ns(true)?;
        let then = self.block()?;
        let els = self.else_part()?;
        Ok(self.mk(span, ExprKind::If(Box::new(cond), then, els)))
    }

    fn else_part(&mut self) -> Result<Option<Box<Expr>>> {
        if !self.eat_kw("else") {
            return Ok(None);
        }
        if self.is_kw("if") {
            return Ok(Some(Box::new(self.if_expr()?)));
        }
        let span = self.span();
        let b = self.block()?;
        Ok(Some(Box::new(self.mk(span, ExprKind::Block(b)))))
    }

    fn loop_expr(&mut self, label: Option<String>) -> Result<Expr> {
        let span = self.span();
        if self.eat_kw("loop") {
            let b = self.block()?;
            return Ok(self.mk(span, ExprKind::Loop(label, b)));
        }
        if self.eat_kw("while") {
            if self.eat_kw("let") {
                let pat = self.pattern()?;
                self.expect("=")?;
                let scrut = self.expr_ns(true)?;
                let b = self.block()?;
                return Ok(self.mk(span, ExprKind::WhileLet(label, pat, Box::new(scrut), b)));
            }
            let cond = self.expr_ns(true)?;
            let b = self.block()?;
            return Ok(self.mk(span, ExprKind::While(label, Box::new(cond), b)));
        }
        if self.eat_kw("for") {
            let pat = self.pattern()?;
            if !self.eat_kw("in") {
                return Err(err(self.span(), "expected `in`"));
            }
            let it = self.expr_ns(true)?;
            let b = self.block()?;
            return Ok(self.mk(span, ExprKind::For(label, pat, Box::new(it), b)));
        }
        Err(err(span, "expected a loop after the label"))
    }

    fn macro_call(&mut self, name: String, span: Span) -> Result<Expr> {
        let close = match self.bump() {
            Tok::Punct("(") => ")",
            Tok::Punct("[") => "]",
            Tok::Punct("{") => "}",
            _ => return Err(err(span, "expected macro arguments")),
        };
        if name == "vec" {
            if self.eat(close) {
                return Ok(self.mk(span, ExprKind::Macro(name, Vec::new())));
            }
            let first = self.expr()?;
            if self.eat(";") {
                let n = self.expr()?;
                self.expect(close)?;
                return Ok(self.mk(
                    span,
                    ExprKind::Macro("vec_repeat".to_string(), vec![first, n]),
                ));
            }
            let mut v = vec![first];
            while self.eat(",") {
                if self.is(close) {
                    break;
                }
                v.push(self.expr()?);
            }
            self.expect(close)?;
            return Ok(self.mk(span, ExprKind::Macro(name, v)));
        }
        if !FORMAT_MACROS.contains(&name.as_str()) && name != "matches" {
            return Err(err(span, &format!("unsupported macro `{name}!`")));
        }
        if name == "matches" {
            let e = self.expr()?;
            self.expect(",")?;
            let pat = self.pattern()?;
            let guard = if self.eat_kw("if") {
                Some(self.expr()?)
            } else {
                None
            };
            self.eat(",");
            self.expect(close)?;
            // matches!(e, p) => match e { p => true, _ => false }
            let t = self.mk(span, ExprKind::Bool(true));
            let f = self.mk(span, ExprKind::Bool(false));
            let wild = self.mk_pat(span, PatKind::Wild);
            let arms = vec![
                Arm {
                    pat,
                    guard,
                    body: t,
                },
                Arm {
                    pat: wild,
                    guard: None,
                    body: f,
                },
            ];
            return Ok(self.mk(span, ExprKind::Match(Box::new(e), arms)));
        }
        let mut args = Vec::new();
        while !self.eat(close) {
            args.push(self.expr()?);
            if !self.eat(",") {
                self.expect(close)?;
                break;
            }
        }
        Ok(self.mk(span, ExprKind::Macro(name, args)))
    }
}

/// Whether `{` after a path starts a struct literal: `Name { field: ...`,
/// `Name { field, ...`, `Name { }` or `Name { ..base }`.
fn is_struct_lit_start(p: &Parser) -> bool {
    match (p.peek_at(1), p.peek_at(2)) {
        (Tok::Punct("}"), _) => true,
        (Tok::Punct(".."), _) => true,
        (Tok::Ident(_), Tok::Punct(":")) => !matches!(p.peek_at(3), Tok::Punct(":")),
        (Tok::Ident(_), Tok::Punct(",")) => true,
        (Tok::Ident(_), Tok::Punct("}")) => true,
        (Tok::Int(..), Tok::Punct(":")) => true,
        _ => false,
    }
}

fn ends_with_block(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::If(..)
            | ExprKind::IfLet(..)
            | ExprKind::While(..)
            | ExprKind::WhileLet(..)
            | ExprKind::Loop(..)
            | ExprKind::For(..)
            | ExprKind::Match(..)
            | ExprKind::Block(..)
    )
}

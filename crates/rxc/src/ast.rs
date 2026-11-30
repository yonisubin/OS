//! Abstract syntax tree.

use crate::Span;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

pub type NodeId = u32;

#[derive(Debug, Clone)]
pub struct PathSeg {
    pub name: String,
    pub generics: Vec<TypeExpr>,
}

#[derive(Debug, Clone)]
pub struct Path {
    pub segs: Vec<PathSeg>,
    pub span: Span,
}

impl Path {
    pub fn last(&self) -> &str {
        &self.segs.last().unwrap().name
    }
    pub fn is_single(&self) -> bool {
        self.segs.len() == 1 && self.segs[0].generics.is_empty()
    }
}

#[derive(Debug, Clone)]
pub enum TypeExpr {
    Path(Path),
    Ref(bool, Box<TypeExpr>),
    Ptr(bool, Box<TypeExpr>),
    Array(Box<TypeExpr>, Box<Expr>),
    Slice(Box<TypeExpr>),
    Tuple(Vec<TypeExpr>),
    Never,
    Infer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub id: NodeId,
    pub span: Span,
    pub kind: ExprKind,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(u64, Option<String>),
    Bool(bool),
    Char(u32),
    Byte(u8),
    Str(String),
    Path(Path),
    Call(Box<Expr>, Vec<Expr>),
    MethodCall(Box<Expr>, PathSeg, Vec<Expr>),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Unary(UnOp, Box<Expr>),
    Ref(bool, Box<Expr>),
    Deref(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Assign(Box<Expr>, Box<Expr>),
    AssignOp(BinOp, Box<Expr>, Box<Expr>),
    Cast(Box<Expr>, TypeExpr),
    If(Box<Expr>, Block, Option<Box<Expr>>),
    IfLet(Pat, Box<Expr>, Block, Option<Box<Expr>>),
    While(Option<String>, Box<Expr>, Block),
    WhileLet(Option<String>, Pat, Box<Expr>, Block),
    Loop(Option<String>, Block),
    For(Option<String>, Pat, Box<Expr>, Block),
    Match(Box<Expr>, Vec<Arm>),
    Block(Block),
    Return(Option<Box<Expr>>),
    Break(Option<String>, Option<Box<Expr>>),
    Continue(Option<String>),
    Struct(Path, Vec<(String, Expr)>, Option<Box<Expr>>),
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    ArrayRepeat(Box<Expr>, Box<Expr>),
    Range(Option<Box<Expr>>, Option<Box<Expr>>, bool),
    Try(Box<Expr>),
    /// `name!(args)`; for formatting macros the first arg is the format
    /// string literal.
    Macro(String, Vec<Expr>),
}

#[derive(Debug, Clone)]
pub struct Arm {
    pub pat: Pat,
    pub guard: Option<Expr>,
    pub body: Expr,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let(Pat, Option<TypeExpr>, Option<Expr>),
    Expr(Expr),
    Item(Box<Item>),
}

#[derive(Debug, Clone)]
pub struct Pat {
    pub id: NodeId,
    pub span: Span,
    pub kind: PatKind,
}

#[derive(Debug, Clone)]
pub enum PatKind {
    Wild,
    Rest,
    Bind {
        name: String,
        mutable: bool,
        by_ref: bool,
        sub: Option<Box<Pat>>,
    },
    Lit(Box<Expr>),
    Range(Box<Expr>, Box<Expr>),
    Tuple(Vec<Pat>),
    TupleStruct(Path, Vec<Pat>),
    Struct(Path, Vec<(String, Pat)>),
    Path(Path),
    Or(Vec<Pat>),
    Ref(Box<Pat>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfKind {
    Value,
    Ref,
    RefMut,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub pat: Pat,
    pub ty: TypeExpr,
}

#[derive(Debug, Clone)]
pub struct FnDef {
    pub name: String,
    pub generics: Vec<String>,
    pub self_kind: Option<SelfKind>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub body: Option<Block>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Fields {
    Named(Vec<(String, TypeExpr)>),
    Tuple(Vec<TypeExpr>),
    Unit,
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub name: String,
    pub generics: Vec<String>,
    pub fields: Fields,
}

#[derive(Debug, Clone)]
pub struct Variant {
    pub name: String,
    pub fields: Fields,
    pub discriminant: Option<Expr>,
}

#[derive(Debug, Clone)]
pub struct EnumDef {
    pub name: String,
    pub generics: Vec<String>,
    pub variants: Vec<Variant>,
}

#[derive(Debug, Clone)]
pub struct ImplDef {
    pub generics: Vec<String>,
    pub trait_name: Option<Path>,
    pub self_ty: TypeExpr,
    pub fns: Vec<FnDef>,
    pub consts: Vec<(String, TypeExpr, Expr)>,
}

#[derive(Debug, Clone)]
pub enum Item {
    Fn(FnDef),
    Struct(StructDef),
    Enum(EnumDef),
    Impl(ImplDef),
    Trait(String),
    Const(String, TypeExpr, Expr),
    Static(String, bool, TypeExpr, Expr),
    Mod(String, Vec<Item>),
    /// `use path [as alias]` (flattened).
    Use(Vec<String>, String),
    /// `use path::*`.
    UseGlob(Vec<String>),
    /// `mod name;` (to be loaded from a file).
    ModFile(String, Span),
}

# Rust style rules (applications)

Condensed from the Google Rust style guide for application code. Rules
marked **[lint]** are enforced by `cargo clippy`/`rustc` through the
`[lints]` table; the rest are checked by review. Base style: the official
Rust Style Guide (`cargo fmt`, default `rustfmt` settings; skip formatting
only for deliberate alignment or generated code, never for taste).

## Imports
- No glob imports (`use x::*`), except `use super::*` in test modules and
  documented preludes. **[lint]**
- One module per `use` statement: no nested paths inside braces
  (`use a::{b::C, d::E}` → two statements).
- Types: import and use unqualified (`use foo::Bar;` then `Bar`), unless the
  bare name would be ambiguous (e.g. two `Error` types).
- Free functions: call through their module (`fs::read_to_string`, not an
  imported `read_to_string`).
- Traits: import inside the function that needs them, unless the file uses
  them heavily.

## Modules
- Name a file/leaf module after its main type (`foo.rs` for `Foo`).
- Non-leaf modules (`mod.rs`, `lib.rs` with submodules) only declare modules
  and re-export; no implementation there.

## Ownership
- Prefer unique ownership and borrows; use `Rc`/`Arc` only when the
  alternative is unreasonably complex (cloning an `Rc`/`Arc` is fine).
- Don't clone just to avoid borrowing; clone when a real copy is needed.
  **[lint: redundant_clone]**

## Signatures
- Take `&T`, `&[T]`, `&str`, `Option<&T>`, not `&Box<T>`, `&Vec<T>`,
  `&String`, `&Option<T>`. **[lint: ptr_arg]**
- A parameter whose meaning isn't obvious at the call site (especially
  `bool`) becomes an `enum`. **[lint: fn_params_excessive_bools]**
- `impl Into<T>` parameters: rarely in application code.

## Errors
- `Option` for obvious absence; `Result` for recoverable failures that need
  context; `panic!` only for bugs and broken invariants.
- `expect("why this cannot fail")`, not `unwrap()` (tests excepted).
  **[lint: unwrap_used]**
- `if let` / `match` instead of checking then unwrapping. **[lint]**
- `assert!` carries a message explaining the expectation, with values.
  **[lint: missing_assert_message]**
  The lint skips test code, so there it is a review rule; `assert_eq!`
  and `assert_ne!` may go without one, as they print both values.
- Never reach into a poisoned mutex. Don't call `panic::catch_unwind`.
  **[lint: disallowed-methods]**

## Types
- Newtypes for values with different meaning, units or validity rules;
  type aliases only as shorthand for the same meaning.
- Named fields over tuples and tuple structs, except single-field newtypes
  and very local code.
- Options structs (bags of settings with public fields) implement `Default`.

## Traits
- Implement standard traits (`FromStr`, `Display`, `From`, `Add`, ...)
  instead of look-alike methods. **[lint: should_implement_trait]**
- `#[derive]` whenever it produces the right impl. **[lint: derivable_impls]**
- Define a trait only for generic code, `impl`/`dyn` returns, or extension
  traits; otherwise use inherent methods. Extension traits end in `Ext`.
- Add trait impls when they become necessary, not in advance.
- Pair important `From` impls with an explicit constructor (`new`, `from_foo`).
- `Copy` only for small plain values; `Eq`/`Hash` consistent with `PartialEq`;
  `Ord` consistent with `PartialOrd`.

## Naming
- Constructors: `new`, `new_with_foo`, `try_new` (fallible), `from_foo`
  (conversion). `new()` returns `Self`. **[lint]**
- Conversions follow std: `as_` (cheap borrow), `to_` (expensive or owned),
  `into_` (consumes self). **[lint: wrong_self_convention]**
- Accessors: `foo()`, `foo_mut()`, `set_foo()`, `take_foo()`, `replace_foo()`;
  `with_foo(|x| ...)` for closure-based access.
- Lifetimes: descriptive names, except `'a` for one simple input→output link.
  Generic parameters: short, hinting at the kind (`T`, `K`/`V`, `F` for fns).
- No abbreviations an outsider wouldn't know; don't drop letters inside words.

## API shape
- Implementing `len()` means implementing `is_empty()` too. **[lint]**
- `#[must_use]` where ignoring the return value is a mistake (errors,
  computed results, builder methods **[lint: return_self_not_must_use]**).
- Operator overloading only for its mathematical/logical meaning.
- Mark a public fn `const` only if it can stay `const`.
- Don't use items marked `#[doc(hidden)]` that you don't own.

## Iteration and strings
- Plain `for` loops instead of long combinator chains, chains inside a `for`
  header, or `.for_each()`. **[lint: needless_for_each]**
- Explicit types on `.into()`, `.parse()` and non-obvious iterator results.
- `format!`/`write!` to join more than two strings or substitute values.

## Macros
- Prefer functions and types, then `macro_rules!`, then other code
  generation; `proc_macro` last.

## Unsafe and runtime
- Avoid `unsafe`; isolate what remains behind a safe API; every `unsafe`
  block has a `// SAFETY:` comment. **[lint: undocumented_unsafe_blocks]**
- No unstable features. No code before `main()` (no `ctor`-style crates).

## Docs
- Document public items with `///` (module docs `//!`), Markdown, and an
  example where useful; state when a function panics **[lint:
  missing_panics_doc]** and the invariants of any unsafe code. Don't write
  comments that restate the code.

## Database access
- One statement: take `executor: impl PgExecutor<'_>`, so the caller
  passes the pool or its transaction (`&mut *transaction`).
- Several statements: take `connection: &mut PgConnection`; the caller
  begins the transaction when the work needs one.
- `pool.begin()` only where the whole unit of work lives: a command
  handler, a route, a job.
- No `_in` twins (`delete_movie` beside `delete_movie_in`) in new code:
  one function, taking the executor or the connection. Existing functions
  follow the rule when they are next changed.

## Library-only rules (skip in application code)
Apply only to a crate published or shared as a library: return iterators
instead of `Vec`; accept `impl IntoIterator` when only iterating; generics
over `dyn Trait`; `#[non_exhaustive]` on public enums and on public structs
with public fields; anticipate trait impls users will need.

## Helper review job (main agent: send after editing, before committing)
> Read-only style review. Read STYLE.md in full, then run
> `git diff --unified=3 <base>` and review ONLY the added/changed lines
> against the review rules (not the ones marked [lint]; clippy covers
> those). Return a table: file:line | rule (section) | the verbatim line |
> the fix in one line. Report only real violations, at most 20, most
> important first; "none" if clean. End with `Searches run:`.

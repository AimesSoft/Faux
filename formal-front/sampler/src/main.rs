use faux::lexer::{Tok, Token};
use std::cell::RefCell;

thread_local! { static TRIALS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) }; }

mod observer {
    pub use faux::{ast, lexer, walk};
    pub mod parser {
        pub fn parse(tokens: Vec<super::lexer::Token>) -> Result<faux::ast::File, faux::parser::Error> {
            crate::TRIALS.with_borrow_mut(|trials| trials.push(crate::render(&tokens)));
            faux::parser::parse(tokens)
        }
    }
}

fn render(tokens: &[Token]) -> String {
    tokens.iter().map(|token| match &token.tok {
        Tok::Newline => "\n".into(), Tok::Eof => String::new(),
        Tok::Str(text) => format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t")),
        Tok::Sym(text) => text.to_string(),
        Tok::Ident(text) | Tok::Int(text) | Tok::Decimal(text) => text.clone(),
    }).collect::<Vec<_>>().join(" ")
}

#[allow(dead_code)]
mod original {
    include!("../../../fuzz/src/main.rs");
    mod tapped {
        use crate::observer as faux;
        include!("../../../fuzz/src/syntax.rs");
    }
    pub fn sample(seed: u64) {
        let (mut files, _) = generate(seed);
        let serialize = |files: &[SourceFile]| files.iter().map(|file| (&file.path,&file.is_mod,&file.text))
            .map(|entry| serde_json::json!(entry)).collect::<Vec<_>>();
        let base = serialize(&files);
        let index = seed as usize % files.len();
        tapped::check(&files[index].text, seed, &mut [0;10]);
        let canon = crate::render(&faux::lexer::lex(&files[index].text).unwrap());
        let candidates = crate::TRIALS.take().into_iter().filter(|text| text != &canon).collect::<Vec<_>>();
        files[index].text = candidates[seed as usize % candidates.len()].clone();
        println!("{}", serde_json::json!([base, serialize(&files)]));
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let first = args.next().expect("需要样本数或 --seed");
    if first == "--seed" {
        original::sample(args.next().expect("需要种子").parse().expect("种子必须是整数"));
        return;
    }
    let count = first.parse().expect("样本数必须是整数");
    for seed in 0..count { original::sample(seed); }
}

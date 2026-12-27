//! Scanning: comments, directives, includes, embedded data, limits.

use tutti_sfz_file::{Ignored, Limits, ParseError, Resolver, SampleRef, Sfz, Text};
use tutti_sfz_testing::{Files, encode_data};

use super::read;

fn file(path: &str) -> SampleRef {
    SampleRef::File(Text::from(path))
}

fn with(files: &[(&str, &str)], text: &str) -> Sfz {
    tutti_sfz_file::parse(text.as_bytes(), &mut Files(files), &Limits::default()).unwrap()
}

/// Comments end lines and span them; a UTF-8 byte order mark is skipped; a name may hold blanks,
/// and a value ends at the next opcode or header.
///
/// Spec: sfz/header/region, text/syntax#comments, text/syntax#values, text/syntax#bom
#[test]
fn values_end_where_the_next_thing_starts() {
    let sfz = read(
        "\u{feff}// a comment <region> sample=no.wav\n\
         <region> sample=My Kick 1.wav lokey=10 hikey=20 // tail\n\
         /* <region> sample=no.wav\n */<region>sample=a\\b.wav  <region> sample=c.wav",
    );
    let sources: Vec<_> = sfz.regions().iter().map(|r| r.source.clone()).collect();
    assert_eq!(
        sources,
        [file("My Kick 1.wav"), file("a/b.wav"), file("c.wav")]
    );
    assert_eq!(sfz.regions()[0].keys.as_ref().unwrap().start().get(), 10);
    assert!(sfz.ignored().is_empty(), "{:?}", sfz.ignored());
}

/// A definition applies from its line on, may supply part of a name, may name itself, and the
/// shortest defined name after `$` is the one read.
///
/// Spec: sfz/directive/define, text/define#order, text/define#names, text/define#self
#[test]
fn a_define_applies_from_its_line_on() {
    let sfz = read(
        "#define $K 10\n<region> sample=a.wav key=$K\n\
         #define $K 20\n<region> sample=a.wav key=$K\n\
         #define $K $K0\n#define $KE zz\n<region> sample=a.wav lo$KEY=5 hikey=$K\n\
         #define $CC 7\n<region> sample=a.wav locc$CC=127",
    );
    let low = |i: usize| sfz.regions()[i].keys.as_ref().unwrap().start().get();
    assert_eq!((low(0), low(1)), (10, 20));
    // `$K` is "200", so `lo$KEY` is `lo200EY`, which is no opcode.
    assert!(
        matches!(
            sfz.ignored(),
            [Ignored::UnknownOpcode(_, name), Ignored::OutOfRange(..)]
                if name == &Text::from("lo200EY")
        ),
        "{:?}",
        sfz.ignored()
    );
    assert_eq!(sfz.regions()[2].keys.as_ref().unwrap().end().get(), 127);
    assert_eq!(sfz.regions()[3].conditions.controllers[0].number.get(), 7);
}

/// An include is read where it stands: it may hold headers, later opcodes join its last section,
/// and every path is as written from the main file.
///
/// Spec: sfz/directive/include, text/include#order, text/include#paths
#[test]
fn an_include_is_pasted_in_place() {
    let files = [
        (
            "parts/head.sfzh",
            "#include \"parts/key.sfzh\"\n<region> sample=$S.wav",
        ),
        ("parts/key.sfzh", "<group> key=40"),
    ];
    let sfz = with(
        &files,
        "#define $S snare\n#include \"parts\\head.sfzh\"\nvolume=-6\n<region> sample=b.wav",
    );
    assert!(sfz.ignored().is_empty(), "{:?}", sfz.ignored());
    let [first, second] = sfz.regions() else {
        panic!("{:?}", sfz.regions());
    };
    assert_eq!(first.source, file("snare.wav"));
    assert_eq!(first.keys.as_ref().unwrap().start().get(), 40);
    assert_eq!(first.amplifier.volume.get(), -6.0);
    assert_eq!(second.amplifier.volume.get(), 0.0);
}

/// A fault in an included file is listed with that file's name and line.
///
/// Spec: text/faults#location
#[test]
fn a_fault_in_an_include_names_its_file_and_line() {
    let sfz = with(
        &[("x.sfz", "\nbogus=1")],
        "<region> sample=a.wav\n#include \"x.sfz\"",
    );
    let [fault] = sfz.ignored() else {
        panic!("{:?}", sfz.ignored());
    };
    assert_eq!(fault.location().line, 2);
    assert_eq!(sfz.file(fault.location().file), Some(&Text::from("x.sfz")));
}

/// A cycle, a missing file, deep definitions, expansion past the limit, too many regions or
/// definitions and an open comment are each refused with their own error.
///
/// Spec: text/refused#include, text/refused#limits, text/refused#comment
#[test]
fn include_cycles_and_expansion_bombs_are_refused() {
    let small = |change: fn(&mut Limits)| {
        let mut limits = Limits::default();
        change(&mut limits);
        limits
    };
    let refuse = |text: &str, files: &[(&str, &str)], limits: Limits| {
        tutti_sfz_file::parse(text.as_bytes(), &mut Files(files), &limits).unwrap_err()
    };
    let normal = Limits::default();
    let cycle = [("a", "#include \"b\""), ("b", "#include \"a\"")];
    assert!(matches!(
        refuse("#include \"a\"", &cycle, normal),
        ParseError::IncludeCycle { .. }
    ));
    assert!(matches!(
        refuse("#include \"gone\"", &[], normal),
        ParseError::Include { .. }
    ));
    let bomb = "#define $a xxxxxxxxxxxxxxxx\n#define $b $a$a$a$a$a$a$a$a\n\
                #define $c $b$b$b$b$b$b$b$b\n<region> sample=$c";
    assert!(matches!(
        refuse(bomb, &[], small(|l| l.bytes = 500)),
        ParseError::TooLarge { .. }
    ));
    let chain = "#define $b $a\n#define $c $b\n#define $d $c\n<region> sample=$d";
    assert!(matches!(
        refuse(chain, &[], small(|l| l.depth = 2)),
        ParseError::TooDeep { .. }
    ));
    let nest = [("a", "#include \"b\""), ("b", "x=1")];
    assert!(matches!(
        refuse("#include \"a\"", &nest, small(|l| l.depth = 1)),
        ParseError::TooDeep { .. }
    ));
    assert!(matches!(
        refuse(
            "<region> sample=a <region> sample=b",
            &[],
            small(|l| l.regions = 1)
        ),
        ParseError::TooManyRegions { .. }
    ));
    assert!(matches!(
        refuse(
            "#define $a 1\n#define $b 1",
            &[],
            small(|l| l.variables = 1)
        ),
        ParseError::TooManyVariables { .. }
    ));
    assert!(matches!(
        refuse("<region> sample=a /* open", &[], normal),
        ParseError::UnterminatedComment { .. }
    ));
}

/// The data of a `<sample>` is taken byte for byte, comment and header marks included, and a
/// region naming it reads it, wherever it stands.
///
/// Spec: sfz/header/sample, text/sample#data
#[test]
fn embedded_sample_data_is_read_raw() {
    // Bytes whose codes are `//`, `/*`, `<a>`, a line break and each escaped byte.
    let mut bytes: Vec<u8> = b"//*/<a> x=1"
        .iter()
        .map(|c: &u8| c.wrapping_sub(0x2A))
        .collect();
    bytes.extend(0..=255);
    let mut text = b"<region> sample=in.wav\n<sample> name=in.wav data=".to_vec();
    text.extend(encode_data(&bytes, 7));
    text.extend_from_slice(b"\n<region> sample=out.wav");
    let sfz = tutti_sfz_file::parse(&text, &mut Files(&[]), &Limits::default()).unwrap();
    assert_eq!(sfz.embedded(b"in.wav"), Some(bytes.as_slice()));
    assert_eq!(
        sfz.regions()[0].source,
        SampleRef::Embedded(Text::from("in.wav"))
    );
    assert_eq!(sfz.regions()[1].source, file("out.wav"));
    assert!(sfz.ignored().is_empty(), "{:?}", sfz.ignored());
}

/// No prefix of a text makes the parser panic.
///
/// Spec: text/refused#prefixes
#[test]
fn every_prefix_parses_or_is_refused() {
    let text = "#define $A 1\n#include \"i\"\n<control> default_path=d\\ set_cc$A=2\n\
                <curve> v001=1\n<effect> type=delay delay_wet=3\n<group> lfo1_pitch_oncc2=3\n\
                <region> sample=a b.wav key=c#4 /* c */ eg1_time1=1 \u{e9}=1\n<sample> name=n data=ab=c$";
    let bytes = text.as_bytes();
    for end in 0..=bytes.len() {
        let _ = tutti_sfz_file::parse(
            &bytes[..end],
            &mut Files(&[("i", "<region> sample=x")]),
            &Limits::default(),
        );
    }
}

/// Each tolerated fault is listed once, with its line, and has its stated effect.
///
/// Spec: text/faults#listed, sfz/header/control
#[test]
fn each_tolerated_fault_is_listed_with_its_line() {
    let sfz = read(
        "volume=1\n\
         <bogus> volume=2\n\
         <group> volume=12 bend_up=abc count=1.5\n\
         hint_stealing=1\n\
         <region> sample=a.wav nope=1 key=1 key=2\n\
         <region> sample=b.wav lokey=9 hikey=3 script=s\n\
         <region> volume=1\n\
         <region> sample=$gone pan_curvecc1=7\n\
         #what\n\
         <control> pan=1",
    );
    let listed: Vec<String> = sfz.ignored().iter().map(ToString::to_string).collect();
    let at =
        |what: &str, name: &str, line: u32| format!("{what} `{name}` at line {line} of file 0");
    assert_eq!(
        listed,
        [
            at("opcode outside a section", "volume", 1),
            at("unknown header", "bogus", 2),
            at("opcode under the wrong header", "volume", 2),
            at("malformed value", "bend_up", 3),
            at("value out of range, clamped", "volume", 3),
            at("fraction rounded", "count", 3),
            at("hint", "hint_stealing", 4),
            at("unknown opcode", "nope", 5),
            at("repeated opcode", "key", 5),
            at("opcode under the wrong header", "script", 6),
            at("empty range", "lokey..hikey", 6),
            at("region without a sample", "region", 7),
            at("undefined variable", "$gone", 8),
            at("modifier without a depth", "pan_curvecc1", 8),
            at("unreadable directive", "#what", 9),
            at("opcode under the wrong header", "pan", 10),
        ]
    );
    // The clamped value of the group applies, the malformed one does not.
    assert_eq!(sfz.regions()[0].amplifier.volume.get(), 6.0);
    assert_eq!(sfz.regions()[0].pitch.bend_up.get(), 200.0);
    assert_eq!(sfz.regions()[1].keys, None);
    assert_eq!(sfz.regions().len(), 3);
}

/// A `$` with no definition is kept as written and listed by the name after it.
///
/// Spec: text/define#undefined
#[test]
fn an_undefined_name_is_kept_and_listed() {
    let sfz = read("<region> sample=$ab.$cd_1$$.wav");
    assert_eq!(sfz.regions()[0].source, file("$ab.$cd_1$$.wav"));
    let names: Vec<String> = sfz
        .ignored()
        .iter()
        .map(|i| i.name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["$", "$ab", "$cd_1"]);
}

/// A resolver is told how many bytes of text are still allowed. One whose text has no end reads one
/// byte more than that and is refused as too large, and a text of exactly the allowed length is
/// read.
///
/// Spec: text/refused#limits
#[test]
fn an_include_is_read_no_further_than_the_bytes_left() {
    /// A text of spaces, `length` of them or without end, of which `read` counts those handed out.
    struct Spaces {
        length: Option<usize>,
        read: usize,
    }

    impl Resolver for Spaces {
        type Error = std::convert::Infallible;

        fn include(&mut self, _: &[u8], limit: usize) -> Result<Vec<u8>, Self::Error> {
            let length = self.length.unwrap_or(usize::MAX);
            let text: Vec<u8> = std::iter::repeat_n(b' ', length.min(limit + 1)).collect();
            self.read = text.len();
            Ok(text)
        }
    }

    let main = b"#include \"a\"";
    let mut limits = Limits::default();
    limits.bytes = 100;
    // The main text is counted first.
    let left = limits.bytes - main.len();

    let mut endless = Spaces {
        length: None,
        read: 0,
    };
    let error = tutti_sfz_file::parse(main, &mut endless, &limits).unwrap_err();
    assert!(matches!(error, ParseError::TooLarge { .. }), "{error:?}");
    assert_eq!(endless.read, left + 1);

    let mut exact = Spaces {
        length: Some(left),
        read: 0,
    };
    tutti_sfz_file::parse(main, &mut exact, &limits).unwrap();
}

//! A record whose fields all have a fixed size is one packed vector, field 0
//! at the left (IEEE 1076-2008 §5.3.3), and so is an array of up to 8192 bits
//! of such records or of arrays (§5.3.2). A part of one is one part-select.
//! Anything else keeps its struct or its dynamic array.

use xezim_core::vhdl;

fn lowered(src: &str) -> String {
    vhdl::lower_design(&[("work", "t.vhd", src.as_bytes())])
        .unwrap_or_else(|e| panic!("{}", e.join("\n")))
}

/// The text of the lowered function `name`.
fn function<'a>(sv: &'a str, name: &str) -> &'a str {
    let start = sv
        .find(&format!("function automatic void {name}("))
        .expect("function");
    let end = sv[start..].find("\n  endfunction").expect("function end");
    &sv[start..start + end]
}

/// hdr_t has 4 x 4 + 1 = 17 bits, rec_t 17 + 32 + 32 = 81, arr_t 324.
const DESIGN: &str = r#"
library ieee;
use ieee.std_logic_1164.all;
entity t is end;
architecture a of t is
  type hdr_t is record
    a : std_ulogic_vector(3 downto 0);
    b : boolean;
  end record;
  type rec_t is record
    h : hdr_t;
    n : integer range -8 to 7;
    v : std_ulogic_vector(7 downto 0);
  end record;
  type arr_t is array (0 to 3) of rec_t;
  type mix_t is record
    r : real;
    h : hdr_t;
    k : arr_t;
  end record;
  type ints_t is array (0 to 3) of integer;
  signal s : rec_t;
  signal m : arr_t;
  signal x : mix_t;
  signal i : ints_t;
  signal d : arr_t;
  signal j : integer := 0;
begin
  p0 : process begin
    s.h.a(2) <= '1';
    s.n <= -3;
    m(1).h.a <= "0101";
    d(j).v(3 downto 0) <= s.v(7 downto 4);
    x.h.b <= true;
    x.k(2).h.b <= d(j).h.b;
    i(1) <= 7;
    wait on j;
  end process;
  p1 : process begin
    m(3).v <= x"A5" after 5 ns, x"5A" after 8 ns;
    wait;
  end process;
end;
"#;

/// §5.3.3: a record whose fields all have a fixed size is one vector, and a
/// field or a slice of one is a part-select of it.
#[test]
fn record_of_fixed_size_is_one_vector() {
    let sv = lowered(DESIGN);
    assert!(sv.contains("bit [80:0] vh_s0, vh_s0_last;"), "s");
    // n is 32 bits above the 32 of v.
    assert!(function(&sv, "vh_upd0").contains("nv[63:32] = vh_dv0_0[63:32];"));
    // The slice of v read at the left end of its 8 elements.
    assert!(sv.contains(" = vh_s0[31:16];"), "s.v(7 downto 4)");
}

/// §5.3.2: so is an array of such records. A field of an element is a
/// part-select at the element's checked and scaled index.
#[test]
fn array_of_records_is_one_vector() {
    let sv = lowered(DESIGN);
    assert!(sv.contains("bit [323:0] vh_s1, vh_s1_last;"), "m");
    assert!(sv.contains("bit [323:0] vh_s4, vh_s4_last;"), "d");
    // d(j).h.b, bit 64 of an element: the index is checked, then scaled.
    assert!(sv.contains(" = vh_s4[(81 * (3 - (vh_ix(vh_s5, 64'sd0, 64'sd3, 0, "));
    assert!(sv.contains(")))) + (64) +: 1];"));
}

/// §5.3.3: a real has no fixed bits here. The record stays a struct, and its
/// other fields are vectors.
#[test]
fn record_with_a_real_is_a_struct_of_vectors() {
    let sv = lowered(DESIGN);
    assert!(sv.contains("typedef struct { real f0; bit [16:0] f1; bit [323:0] f2; }"));
}

/// §5.3.2: elements of an integer array keep their own type.
#[test]
fn array_of_integers_stays_dynamic() {
    let sv = lowered(DESIGN);
    assert!(sv.contains("vh_a_i32 vh_s3, vh_s3_last;"), "i");
}

/// §14.7.2: each process drives the elements it assigns and no others. The
/// update takes from a process's driver only those bits.
#[test]
fn update_takes_from_each_driver_its_own_bits() {
    let sv = lowered(DESIGN);
    let update = function(&sv, "vh_upd1");
    let copies: Vec<&str> = update.lines().filter(|l| l.contains("= vh_dv1_")).collect();
    assert_eq!(copies.len(), 2, "{update}");
    // m(1).h.a by p0, m(3).v by p1.
    assert!(
        copies[0].contains("for (k = 1; k <= 1; k++)") && copies[0].contains("+: 16] = vh_dv1_0[")
    );
    assert!(
        copies[1].contains("for (k = 3; k <= 3; k++)") && copies[1].contains("+: 32] = vh_dv1_1[")
    );
}

/// §10.5.2.2: a delayed assignment to a field has its own transactions, one
/// list for each scalar element.
#[test]
fn delayed_field_assignment_keeps_its_transactions() {
    let sv = lowered(DESIGN);
    assert!(sv.contains("function automatic void vh_drs_1_1_c"));
    assert!(sv.contains("64'sd5000000") && sv.contains("64'sd8000000"));
}

/// §5.3.2: 256 elements of 32 bits are one vector; with one more the array is
/// dynamic, its elements still vectors.
#[test]
fn array_of_arrays_is_one_vector_up_to_8192_bits() {
    let words = |last: u32| {
        lowered(&format!(
            "library ieee; use ieee.std_logic_1164.all;
             entity t is end; architecture a of t is
               type words_t is array (0 to {last}) of std_ulogic_vector(7 downto 0);
               signal w : words_t;
             begin
               process begin w(3) <= x\"42\"; wait; end process;
             end;"
        ))
    };
    assert!(words(255).contains("bit [8191:0] vh_s0, vh_s0_last;"));
    assert!(words(256).contains("vh_a_pk4_8 vh_s0, vh_s0_last;"));
}

/// IEEE 1800-2023 §11.5.1: a part-select has no select. A field of a record
/// in a record is one part-select of the outermost vector.
#[test]
fn no_select_of_a_part_select() {
    let wide = r#"
entity t is end;
architecture a of t is
  type el_t is record a : bit; d : bit_vector(7 downto 0); end record;
  type el_arr is array (natural range <>) of el_t;
  type hw_t is record other : bit; arr : el_arr(0 to 1023); end record;
  signal hw : hw_t;
  signal y : bit;
begin
  p : process begin
    for i in 0 to 1023 loop hw.arr(i).a <= '1'; hw.arr(i).d <= x"3C"; end loop;
    wait;
  end process;
  process (all)
    variable r : bit;
  begin
    r := '0';
    for i in 0 to 1023 loop r := r or hw.arr(i).a or hw.arr(i).d(0); end loop;
    y <= r;
  end process;
end;
"#;
    for src in [DESIGN, wide] {
        for line in lowered(src).lines() {
            let mut open = Vec::new();
            for (k, c) in line.char_indices() {
                match c {
                    '[' => open.push(false),
                    ':' => {
                        if let Some(top) = open.last_mut() {
                            *top = true;
                        }
                    }
                    ']' => {
                        let range = open.pop().unwrap_or(false);
                        assert!(!(range && line[k + 1..].starts_with('[')), "{line}");
                    }
                    _ => {}
                }
            }
        }
    }
}

/// §5.3.2.2: an array constant without an index constraint takes the bounds of
/// its value. It is a struct with bounds, the aggregate a vector.
#[test]
fn a_constant_takes_the_bounds_of_a_packed_aggregate() {
    let sv = lowered(
        r#"
library ieee;
use ieee.std_logic_1164.all;
entity t is end;
architecture a of t is
  type pair_t is record p, q : std_ulogic; end record;
  type pairs_t is array (natural range <>) of pair_t;
  constant c : pairs_t := (('0', '1'), ('1', '0'), ('1', '1'));
  constant v : std_ulogic_vector := ('0', '1', 'X');
begin
  process begin
    report integer'image(c'left) & std_ulogic'image(c(1).p) & to_string(v);
    wait;
  end process;
end;
"#,
    );
    for (name, call) in [("_c = ", "_pk8_3("), ("_v = ", "_pk4_3(")] {
        let line = sv
            .lines()
            .find(|l| l.trim_start().starts_with("vh_o") && l.contains(name))
            .expect("the constant's value");
        assert!(line.contains(call), "a vector stored as a struct: {line}");
    }
}

/// WRITE to a file evaluates its value once (§5.5.2, §9.3.3.1), also where
/// the calls in an aggregate become statements before the write.
#[test]
fn a_value_written_to_a_file_is_evaluated_once() {
    for (ty, value) in [
        ("vec_t", "(nx, '0', nx, '1')"),
        ("vec_t", "(0 => nx, 3 => nx, others => '0')"),
        ("vec_t", "vec_t'(nx & \"00\" & nx)"),
        ("pair_t", "((nx, \"01\"), ('1', nx & '0'))"),
        ("item_t", "(nx, nx & '1')"),
    ] {
        let sv = lowered(&format!(
            r#"
library ieee;
use ieee.std_logic_1164.all;
entity t is end;
architecture a of t is
  subtype vec_t is std_ulogic_vector(0 to 3);
  type item_t is record
    s : std_ulogic;
    v : std_ulogic_vector(1 downto 0);
  end record;
  type pair_t is array (0 to 1) of item_t;
  type file_t is file of {ty};
  shared variable n : integer := 0;
  impure function nx return std_ulogic is
  begin
    n := n + 1;
    if n mod 2 = 0 then return '1'; end if;
    return '0';
  end;
begin
  process
    file f : file_t open write_mode is "x.bin";
  begin
    write(f, {value});
    wait;
  end process;
end;
"#
        ));
        let calls: usize = sv
            .lines()
            .filter(|l| !l.contains("function "))
            .map(|l| l.matches("_nx(").count())
            .sum();
        assert_eq!(calls, 2, "{ty}: {value} in:\n{sv}");
    }
}

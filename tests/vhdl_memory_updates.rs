//! The update of a memory signal (an array with one zero-delay driver)
//! copies and compares only the words written since the last one
//! (§14.7.3.2, §14.7.3.4); every other driver keeps the whole copy.

use xezim_core::vhdl;

/// The memories here have 1024 words: a small array of vectors can be stored
/// as one vector, and that has no words to update one by one.
fn lower(decls: &str, body: &str) -> String {
    let src = format!(
        "library ieee; use ieee.std_logic_1164.all;
         entity t is end;
         architecture a of t is
           type mem_t is array (0 to 1023) of std_ulogic_vector(15 downto 0);
           {decls}
         begin {body} end;"
    );
    vhdl::lower_design(&[("work", "mem.vhd", src.as_bytes())])
        .unwrap_or_else(|e| panic!("{}", e.join("\n")))
}

/// The text of function `name`.
fn function<'a>(sv: &'a str, name: &str) -> &'a str {
    let head = format!("function automatic void {name}(");
    let start = sv
        .find(&head)
        .unwrap_or_else(|| panic!("no {name} in:\n{sv}"));
    let len = sv[start..].find("endfunction").unwrap();
    &sv[start..start + len]
}

/// Signal `s` is updated by its written words: no loop over all of them,
/// no comparison of two whole arrays.
fn by_words(sv: &str, s: usize) {
    let f = function(sv, &format!("vh_updw{s}"));
    assert!(f.contains(&format!("i < vh_wn{s}")), "{f}");
    assert!(!f.contains("<= 1023") && !f.contains("nv"), "{f}");
    assert!(sv.contains(&format!("if (vh_s{s}_act) vh_updw{s}();")));
    assert!(!sv.contains(&format!("vh_upd{s}(0)")));
}

fn by_whole_copy(sv: &str, s: usize) {
    assert!(!sv.contains(&format!("vh_updw{s}(")), "{sv}");
    assert!(sv.contains(&format!("vh_s{s}_last = vh_s{s};")), "{sv}");
}

const WRITE: &str = "process (clk) begin if rising_edge(clk) then m(i) <= d; end if; end process;";
const SIGS: &str = "signal m : mem_t; signal clk : std_ulogic; signal i : natural range 0 to 1023; \
                    signal d : std_ulogic_vector(15 downto 0);";

#[test]
fn a_word_write_updates_one_word() {
    by_words(&lower(SIGS, WRITE), 0);
}

#[test]
fn a_part_of_a_word_notes_its_word() {
    let sv = lower(
        SIGS,
        "process (clk) begin if rising_edge(clk) then m(i)(7 downto 0) <= d(7 downto 0); end if; end process;",
    );
    by_words(&sv, 0);
    assert!(sv.contains("vh_lkk = vh_lk / 16;"), "{sv}");
}

#[test]
fn memories_of_records_and_of_scalars_are_updated_by_words() {
    let sv = lower(
        "type rec_t is record a : std_ulogic_vector(7 downto 0); n : integer; end record;
         type recs_t is array (0 to 1023) of rec_t; type ints_t is array (0 to 1023) of integer;
         signal r : recs_t; signal n : ints_t; signal i : natural range 0 to 1023;",
        "process (i) begin r(i).n <= i; n(i) <= i; end process;",
    );
    by_words(&sv, 0);
    by_words(&sv, 1);
}

#[test]
fn a_small_array_keeps_the_whole_copy() {
    let sv = lower(
        "type few_t is array (0 to 3) of std_ulogic_vector(15 downto 0);
         signal m : few_t; signal i : natural range 0 to 3;",
        "process (i) begin m(i) <= (others => '1'); end process;",
    );
    by_whole_copy(&sv, 0);
}

#[test]
fn delays_and_several_drivers_keep_the_whole_copy() {
    by_whole_copy(
        &lower(SIGS, "process (i) begin m(i) <= d after 1 ns; end process;"),
        0,
    );
    by_whole_copy(
        &lower(
            SIGS,
            "process (i) begin m(i) <= transport d after 1 ns; end process;",
        ),
        0,
    );
    by_whole_copy(
        &lower(
            SIGS,
            "p : process (i) begin m(1) <= d; end process; q : process (i) begin m(2) <= d; end process;",
        ),
        0,
    );
}

#[test]
fn a_forced_memory_keeps_the_whole_copy() {
    let sv = lower(
        SIGS,
        &format!(
            "{WRITE} process begin m <= force (others => (others => '0')); wait; end process;"
        ),
    );
    by_whole_copy(&sv, 0);
}

//! The compact language reference printed by `spec` (kept under 600 tokens).

pub const SPEC: &str = r#"TINYEDA SCRIPT (.eda): one statement per line, # comment, mm
values 10k 4k7 100n 3.3V 16MHz; math + - * / ^ sqrt ln exp min max e24() pi; let r = 10k
PARTS REF = TYPE(value, package, key=val)
 R C L CP(+,-) D(A,K) zener=V LED(color) NPN/PNP(B,E,C) NMOS/PMOS(G,S,D) Crystal Button
 Opamp(OUT,IN+,IN-,V+,V-) LM358 NE555 LDO(3.3) ATtiny85 ATmega328P HC595
 Header(1x4|2x5) Terminal(2) USBC(VBUS,GND,CC1,CC2) Barrel(VIN,GND) Hole(M3)
 sim-only: V(5) V(pulse="v1 v2 td tr tf pw per") V(sin="off amp f") I(1m) (+,-) ac=1; R(10, VIRTUAL)
 IC(SOIC-8, pins="VCC/p GND/p SDA/io INT/o? NC/nc") pins in pad order; i o io p po pas oc nc; ?=optional
 def BME = IC(...) then U2 = BME(); R[1..8] = R(330) makes R1..R8
 packages: SOIC-N QFN-N TQFP-N DIP-N SOT-23-5 ...; `tinyeda parts R` lists them
CONNECT VCC ~ R1 ~ LED1 ~ GND (chain: left pin, right pin)
 U1.OUT ~ R2.1 (pin or pad); VCC ~ C1, C2 ~ GND (comma = parallel)
 D[0..7] ~ U1.PB[0..7] (bus by index); nc U1.5
NETS net VCC volt=5 width=0.5 clearance=0.3; net AGND gnd
MODULES module Div(top, bot, ratio=0.5) { RA = R(10k) ... }; X1 = Div(VCC, GND) makes X1_RA
BOARD board 50x30 corner=1 | board auto
 rules track=0.25 clearance=0.2 via=0.6 drill=0.3 edge=0.3
 place U1 at 20 15 rot 90 | near U1.VCC | right_of U1 gap 2 | edge left
 pour GND (default) | pour none
SIM sim op | sim tran 10m step=10u ic=0 | sim ac 10 100k; probe OUT I(R1)
CLI: check inspect schematic board drc sim build --json
"#;

#[cfg(test)]
mod tests {
    #[test]
    fn spec_is_short() {
        // a rough upper bound on tokens: about 3.5 characters per token for this kind of text
        assert!(super::SPEC.len() < 2100, "{}", super::SPEC.len());
    }
}

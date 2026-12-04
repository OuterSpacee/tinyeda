"""Parse tinyeda's fabrication and KiCad outputs with independent libraries.

usage: python tools/verify_outputs.py BUILD_DIR [BUILD_DIR ...]

Checks per build directory (made by `tinyeda build FILE -o DIR`):
  gerbonara  reads every Gerber and drill file; layer stack identified; board outline bounds
  pygerber   parses every Gerber file (syntax)
  kiutils    loads the .kicad_pcb and .kicad_sch; counts footprints, tracks, vias, symbols
  fields     checks, on what kiutils read, the fields the KiCad format documentation lists:
             footprint tstamp/path/attr, pad net/tstamp/pinfunction/pintype, graphic tstamps,
             zone fields, plot settings, symbol property ids, footprint path = symbol uuid
  sexpdata   parses both KiCad files as S-expressions
"""
import sys, os, glob

def check_dir(d):
    out = {}
    gdir = os.path.join(d, "gerber")
    gbrs = sorted(glob.glob(os.path.join(gdir, "*.gbr")))
    drls = sorted(glob.glob(os.path.join(gdir, "*.drl")))
    # gerbonara
    from gerbonara import GerberFile, ExcellonFile, LayerStack
    objs = 0
    for f in gbrs:
        g = GerberFile.open(f)
        objs += len(g.objects)
    holes = 0
    for f in drls:
        e = ExcellonFile.open(f)
        holes += len(e.objects)
    stack = LayerStack.open(gdir)
    sides = sorted(f"{k[0]} {k[1]}" for k in stack.graphic_layers.keys())
    outline = stack.outline
    bb = outline.bounding_box() if outline is not None else None
    out["gerbonara"] = f"{len(gbrs)} gerbers ({objs} objects), {len(drls)} drill files ({holes} holes), layers: {', '.join(sides)}; outline bbox {bb}"
    # pygerber
    from pygerber.gerberx3.api.v2 import GerberFile as PG
    n = 0
    for f in gbrs:
        PG.from_file(f).parse()
        n += 1
    out["pygerber"] = f"{n} gerbers parsed"
    # kiutils
    from kiutils.board import Board
    from kiutils.schematic import Schematic
    pcb = glob.glob(os.path.join(d, "*.kicad_pcb"))[0]
    sch = glob.glob(os.path.join(d, "*.kicad_sch"))[0]
    b = Board().from_file(pcb)
    segs = [t for t in b.traceItems if type(t).__name__ == "Segment"]
    vias = [t for t in b.traceItems if type(t).__name__ == "Via"]
    pads = sum(len(f.pads) for f in b.footprints)
    out["kiutils pcb"] = f"{len(b.footprints)} footprints, {pads} pads, {len(segs)} segments, {len(vias)} vias, {len(b.nets)} nets, {len(b.zones)} zones"
    s = Schematic().from_file(sch)
    out["kiutils sch"] = f"{len(s.schematicSymbols)} symbols, {len(s.libSymbols)} library symbols, {len(s.globalLabels)} net labels, {len(s.noConnects)} no-connect marks"
    out["fields"] = check_fields(b, s)
    # sexpdata
    import sexpdata
    for f in (pcb, sch):
        with open(f, encoding="utf-8") as fh:
            sexpdata.loads(fh.read())
    out["sexpdata"] = "both files parse"
    return out

def check_fields(b, s):
    """Field-by-field checks against the documented format; raises on the first problem."""
    def need(cond, what):
        if not cond:
            raise AssertionError(what)
    need(b.version and b.generator == "tinyeda", "header version/generator")
    need(b.setup is not None and b.setup.packToMaskClearance is not None, "setup pad_to_mask_clearance")
    need(b.setup.plotSettings is not None, "setup pcbplotparams")
    need(any(l.name == "Edge.Cuts" for l in b.layers), "Edge.Cuts layer")
    need(b.nets and b.nets[0].number == 0, "net 0")
    sym_ids = {x.uuid for x in s.schematicSymbols}
    ids = set()
    def unique(t, what):
        need(t, f"{what} has no tstamp")
        need(t not in ids, f"duplicate id {t}")
        ids.add(t)
    pads = 0
    for f in b.footprints:
        ref = next((g.text for g in f.graphicItems if type(g).__name__ == "FpText" and g.type == "reference"), "?")
        unique(f.tstamp, f"footprint {ref}")
        need(f.path and f.path.lstrip("/") in sym_ids, f"footprint {ref} path {f.path} is not a schematic symbol")
        need(f.attributes is not None and f.attributes.type in ("smd", "through_hole"), f"footprint {ref} attr")
        for g in f.graphicItems:
            unique(g.tstamp, f"{ref} {type(g).__name__}")
            need(g.layer, f"{ref} {type(g).__name__} layer")
        for p in f.pads:
            pads += 1
            unique(p.tstamp, f"{ref} pad {p.number}")
            need(p.layers, f"{ref} pad {p.number} layers")
            if p.type != "np_thru_hole" and p.net is not None:
                need(p.pinFunction and p.pinType, f"{ref} pad {p.number} pinfunction/pintype")
    for t in b.traceItems:
        unique(t.tstamp, type(t).__name__)
    for g in b.graphicItems:
        unique(g.tstamp, type(g).__name__)
    for z in b.zones:
        unique(z.tstamp, "zone")
        need(z.net is not None and z.netName and z.hatch and z.clearance is not None and z.minThickness is not None, "zone fields")
        need(z.fillSettings is not None and z.polygons, "zone fill settings / polygon")
    for ls in s.libSymbols:
        need([(p.key, p.id) for p in ls.properties][:4] == [("Reference", 0), ("Value", 1), ("Footprint", 2), ("Datasheet", 3)], f"{ls.libId} property ids")
    for x in s.schematicSymbols:
        need([(p.key, p.id) for p in x.properties][:4] == [("Reference", 0), ("Value", 1), ("Footprint", 2), ("Datasheet", 3)], "symbol property ids")
    return f"ok ({len(b.footprints)} footprints, {pads} pads, {len(ids)} board ids unique, every footprint linked to its symbol)"

if __name__ == "__main__":
    bad = 0
    for d in sys.argv[1:]:
        print(f"== {d}")
        try:
            for k, v in check_dir(d).items():
                print(f"  {k}: {v}")
        except Exception as e:
            bad += 1
            print(f"  FAILED: {type(e).__name__}: {e}")
    sys.exit(1 if bad else 0)

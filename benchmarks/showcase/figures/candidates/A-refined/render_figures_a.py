#!/usr/bin/env python3
"""render_figures_a.py — "Direction A" refined figure set for the LLooM v2 benchmark showcase.

Dark-theme, publication-grade rebuilds of the three showcase figures: the visual
defects of the current versions are fixed and the frozen bootstrap confidence
intervals are added.

Corresponding showcase figures (CANDIDATES — the pinned originals are never touched):

  fig 1  routerbench_quality_cost_refined        <- figures/routerbench_quality_cost.png
  fig 2  systembench_composition_refined         <- figures/systembench_composition.png
  fig 3  semantic_protocol_sensitivity_refined   <- figures/semantic_protocol_sensitivity.png

Run (from the repo root):

  /Users/orange/.cache/lloom-figvenv/bin/python benchmarks/showcase/figures/candidates/A-refined/render_figures_a.py

Optional arguments: one or more of ``routerbench`` / ``systembench`` / ``semantic``
to render a subset; ``--strict`` turns layout-audit warnings into a non-zero exit.

Outputs (written next to this script, nowhere else):
  <name>.png  (300 dpi, opaque dark background) · <name>.svg (editable text) · <name>.pdf
  Re-running reproduces byte-identical files (no timestamps, fixed SVG id salt).

Data sources — every plotted / printed number is READ at run time from these
frozen files (SHA-256 verified against the showcase manifest):

  fig 1  benchmarks/showcase/figure_data/routerbench_v02_frontier.csv
         benchmarks/routerbench/reports/v02_test_report.json            (bootstrap_ci, runs, notes)
  fig 2  benchmarks/showcase/figure_data/systembench_v01_composition.csv
         benchmarks/systembench/reports/v01_report.json                 (routing_gain_*, bootstrap_ci)
         benchmarks/systembench/manifests/frozen_manifest_v01.json      (test_freeze.total_nodes)
  fig 3  benchmarks/showcase/figure_data/semantic_protocol_sensitivity.csv
         benchmarks/systembench/reports/s12_5_protocol_stability.json   (tier_means, winner_agreement)
         benchmarks/systembench/matrices/semantic_outcomes_l1.jsonl     (L1 winner agreement, cell counts)

Authored 2026-11-23 · matplotlib 3.11.2 / Python 3.12 · standard library + matplotlib only.
House style adapted from ChenLiu-1996/figures4papers (CC BY-NC 4.0): clean spines,
direct labelling, one type scale, PNG + SVG + PDF export — re-tuned for a dark canvas.
"""
from __future__ import annotations

import argparse
import ast
import csv
import hashlib
import json
import re
import sys
from collections import Counter, defaultdict
from pathlib import Path

import matplotlib as mpl

mpl.use("Agg")  # headless + deterministic raster output; must precede pyplot
import matplotlib.pyplot as plt  # noqa: E402
import matplotlib.text as mtext  # noqa: E402
from matplotlib import patches, transforms  # noqa: E402
from matplotlib.colors import to_rgba  # noqa: E402
from matplotlib.lines import Line2D  # noqa: E402
from matplotlib.ticker import FuncFormatter, MultipleLocator, NullLocator  # noqa: E402

# =============================================================================
# DESIGN TOKENS — every figure reads from this block
# =============================================================================
BG = "#0f1424"            # canvas background
PANEL_FACE = "#161d33"    # axes / panel background
GRID = (1.0, 1.0, 1.0, 0.07)   # rgba(255,255,255,0.07) as matplotlib RGBA tuple
SPINE = (1.0, 1.0, 1.0, 0.14)  # rgba(255,255,255,0.14)

TEXT_PRIMARY = "#e8ecf5"
TEXT_SECONDARY = "#9aa5bd"
TEXT_MUTED = "#6b7899"
TEXT_ON_FILL = BG         # dark text placed on light fills (bars, tier segments)

# STRATEGY palette — figures 1 and 2 ONLY
STRATEGY = {
    "p2": "#3ddc97",             # LLooM P2 / our policy (hero)
    "best_single": "#f5b544",
    "always_strong": "#ff5d73",
    "ctl_cost": "#8b96b3",       # cost-matched random (control, hollow + dimmer)
    "ctl_share": "#8b7cf6",      # strong-share-matched random (control, hollow + dimmer)
    "oracle": "#6b7899",         # hindsight upper bound (hollow, dashed outline)
}
# TIER palette — figure 3 ONLY, ordered weak → mid → strong (deliberately unlike STRATEGY)
TIER = {"weak": "#60a5fa", "mid": "#a78bfa", "strong": "#f472b6"}
TIER_ORDER = ("weak", "mid", "strong")
# PROFILE encoding — figure 3 ONLY; lightness, not hue
PROFILE = {"P1536": "#6f7fa3", "P4096": "#e8ecf5"}     # slate = tight budget, light = wider budget
PROFILE_ORDER = ("P1536", "P4096")

# Type: Helvetica Neue → Arial → Helvetica. The list is set on font.family directly
# (not via "sans-serif") so matplotlib falls back per glyph (e.g. "→" comes from Arial).
FONT_STACK = ["Helvetica Neue", "Arial", "Helvetica"]
TYPE = {
    "title": 15,
    "panel_title": 11.5,
    "axis_label": 10.5,
    "ticks": 9.5,
    "annotation": 9,
    "footnote": 8,       # also the size of inset ticks / small captions
}
PNG_DPI = 300

# ---- canvas chrome (inches) --------------------------------------------------
MARGIN_L, MARGIN_R = 0.40, 0.50
Y_TITLE = 0.32           # figure title line, from the top
Y_RULE = 0.55            # hairline under the title
Y_PANEL_TITLE = 0.78     # panel title line
SUB_LINE_PITCH = 0.23    # panel sub-lines (annotation / footnote-sized captions)
FOOTNOTE_BOTTOM = 0.20   # centre of the last footnote line, from the bottom
FOOTNOTE_PITCH = 0.17

# ---- figure 1 ------------------------------------------------------------------
FIG1_SIZE = (13.6, 6.75)
FIG1_PANEL_A = dict(left=0.72, top=1.04, width=7.05, height=4.66)      # quality–cost plane
FIG1_PANEL_B = dict(left=8.15, top=1.04, width=4.80, height=4.66)      # forest of bootstrap CIs
FIG1_INSET = dict(left=0.60, bottom=0.25, width=2.00, height=1.35)     # global view, inside panel A
FIG1_X_PAD = (0.16, 0.09)   # zoom window = five-strategy spread + these fractions (left/right)
FIG1_Y_PAD = (0.24, 0.20)   #                                           (bottom/top)
# "csv" anchors the crosshair to the Always Strong point exactly as plotted in the
# figure CSV; "json" uses the full-precision run means from the test report.
CROSSHAIR_BASE = "csv"

# ---- figure 2 ------------------------------------------------------------------
FIG2_SIZE = (14.0, 6.95)
FIG2_PANEL_A = dict(left=2.30, top=1.50, width=5.90, height=4.35)      # routing effect (bars + table)
FIG2_PANEL_B = dict(left=8.85, top=1.50, width=4.65, height=4.35)      # scheduling effect (ranges)
FIG2_ROW_YLIM = (-0.55, 4.30)
SHOW_COMPLETION_DELTA_CI = True   # print the frozen CI of Δcompletion next to the "unchanged" note

# ---- figure 3 ------------------------------------------------------------------
FIG3_SIZE = (14.0, 6.60)
FIG3_AXES_TOP, FIG3_AXES_H = 1.50, 3.80
FIG3_PANEL_A = dict(left=0.95, width=3.55)     # slope chart
FIG3_PANEL_B = dict(left=5.35, width=3.85)     # truncation rate
FIG3_PANEL_C = dict(left=10.05, width=3.45)    # winner distribution
FIG3_GROUP_CENTRES = (0.0, 2.6)                # x centres of the two groups in panels B and C
FIG3_BAR_DX, FIG3_BAR_W = 0.32, 0.36           # bar offset from the group centre, bar width
FIG3_XLIM = (-0.75, 3.35)
FIG3_RATE_YLIM = (0.0, 118.0)                  # % (bars to 100; headroom for labels / brackets)
FIG3_SLOPE_YLIM = (0.80, 1.00)                 # probe tier_means span 0.83–0.97 (all three tiers visible)
FIG3_SLOPE_YTICKS = (0.80, 0.85, 0.90, 0.95, 1.00)

# Display names (override the CSV "strategy" column; fall back to the CSV when absent)
DISPLAY = {
    "lloom": "LLooM P2 Frozen",
    "best_single": "Best Single",
    "always_strong": "Always Strong",
    "cost_matched_random": "Cost-matched Random",
    "strong_share_matched_random": "Strong-share-matched Random",
    "oracle": "Oracle",
}
ROLE_OF_KEY = {  # RouterBench strategy key → STRATEGY role
    "lloom": "p2",
    "best_single": "best_single",
    "always_strong": "always_strong",
    "cost_matched_random": "ctl_cost",
    "strong_share_matched_random": "ctl_share",
    "oracle": "oracle",
}
KEYS = {
    "p2": "lloom",                         # = P2 Frozen = run lloom@softgate0
    "best_single": "best_single",
    "always_strong": "always_strong",
    "cost_matched_random": "cost_matched_random",
    "strong_share_matched_random": "strong_share_matched_random",
    "oracle": "oracle",
}
ROUTERBENCH_POOL = {                       # the footnote's pool label is only valid for these model ids
    "deephermes_3_llama_3_8b_preview", "deepseek_r1_distill_qwen_7b", "intern_s1_mini",
}
ROUTERBENCH_P2_RUN = "lloom@softgate0"     # test-report key that the CSV "lloom" row must match
SYSTEMBENCH_ROWS = (                       # top → bottom
    ("B2_workflow_strong_seq", "always_strong", "B2"),
    ("B3_workflow_strong_par", "always_strong", "B3"),
    ("B4_workflow_p2_par", "p2", "B4"),
    ("O1_node_oracle_par", "oracle", "O1"),
)
ORACLE_BAR_LABEL = "O1 Node Oracle — hindsight upper bound"

# =============================================================================
# INPUTS — paths relative to the repo root
# =============================================================================
OUT_DIR = Path(__file__).resolve().parent
VERIFY_PINNED_HASHES = True   # refuse to render "frozen" figures from unpinned inputs
MANIFESTS = dict(
    showcase="benchmarks/showcase/manifests/showcase_manifest.json",
    inventory="benchmarks/showcase/manifests/source_inventory.json",
)
INPUTS = {  # key → (path, hash lookup key in the showcase manifest / source inventory)
    "routerbench_csv": ("benchmarks/showcase/figure_data/routerbench_v02_frontier.csv",
                        "figure_data/routerbench_v02_frontier.csv"),
    "routerbench_report": ("benchmarks/routerbench/reports/v02_test_report.json", "routerbench_v02_report"),
    "systembench_csv": ("benchmarks/showcase/figure_data/systembench_v01_composition.csv",
                        "figure_data/systembench_v01_composition.csv"),
    "systembench_report": ("benchmarks/systembench/reports/v01_report.json", "systembench_v01_report"),
    "systembench_manifest": ("benchmarks/systembench/manifests/frozen_manifest_v01.json",
                             "systembench_v01_manifest"),
    "semantic_csv": ("benchmarks/showcase/figure_data/semantic_protocol_sensitivity.csv",
                     "figure_data/semantic_protocol_sensitivity.csv"),
    "probe_report": ("benchmarks/systembench/reports/s12_5_protocol_stability.json",
                     "s12_5_4_protocol_stability"),
    "l1_matrix": ("benchmarks/systembench/matrices/semantic_outcomes_l1.jsonl", "s12_6_a_l1_matrix"),
}


# =============================================================================
# Small utilities
# =============================================================================
def um(s: str) -> str:
    """ASCII hyphen-minus → true minus sign (matches matplotlib's tick labels)."""
    return s.replace("-", "\u2212")


def fmt_k(n: int) -> str:
    """10000 → '10k' when divisible by 1000, else thousands-separated."""
    return f"{n // 1000}k" if n % 1000 == 0 else f"{n:,}"


def ordinal(n: int) -> str:
    return f"{n}{'th' if 10 <= n % 100 <= 20 else {1: 'st', 2: 'nd', 3: 'rd'}.get(n % 10, 'th')}"


def sha256_of(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def fail(msg: str) -> None:
    raise SystemExit(f"[render_figures_a] {msg}")


def find_repo_root() -> Path:
    marker = MANIFESTS["showcase"]
    for start in (Path(__file__).resolve().parent, Path.cwd()):
        for cand in (start, *start.parents):
            if (cand / marker).is_file():
                return cand
    fail("could not locate the repo root (no benchmarks/showcase/manifests/showcase_manifest.json "
         "above this script or the current directory)")


# =============================================================================
# Loading — every number comes from here
# =============================================================================
def resolve_inputs(root: Path) -> dict[str, Path]:
    paths = {k: root / rel for k, (rel, _) in INPUTS.items()}
    missing = [p for p in paths.values() if not p.is_file()]
    if missing:
        fail("missing input file(s):\n  " + "\n  ".join(str(p) for p in missing))
    if VERIFY_PINNED_HASHES:
        show = json.loads((root / MANIFESTS["showcase"]).read_text(encoding="utf-8"))
        inv = json.loads((root / MANIFESTS["inventory"]).read_text(encoding="utf-8"))
        pinned = {e["path"]: e["sha256"] for e in show.get("figure_data", [])}
        pinned.update({name: e["sha256"] for name, e in inv.get("inputs", {}).items()})
        for key, (rel, pin_key) in INPUTS.items():
            actual = sha256_of(paths[key])
            expected = pinned.get(pin_key)
            if expected is None:
                fail(f"no pinned SHA-256 for {rel!r} in the showcase manifest / source inventory")
            if actual != expected:
                fail(f"frozen-input check FAILED for {rel}\n     on disk {actual}\n     pinned   {expected}\n"
                     "The showcase manifest no longer matches the input. Re-pin the manifest first, or "
                     "set VERIFY_PINNED_HASHES = False if that is really intended.")
    return paths


def read_csv(path: Path) -> list[dict]:
    with path.open(encoding="utf-8", newline="") as fh:
        return list(csv.DictReader(fh))


def load_routerbench(p: dict[str, Path]) -> dict:
    rows = read_csv(p["routerbench_csv"])
    by_key = {r["key"]: r for r in rows}
    missing = [k for k in KEYS.values() if k not in by_key]
    if missing:
        fail(f"routerbench CSV lacks strategy key(s) {missing}")
    points = {
        k: dict(label=DISPLAY.get(k, by_key[k]["strategy"]),
                quality=float(by_key[k]["quality_mean"]),
                cost_usd=float(by_key[k]["cost_mean_per_query_usd"]),
                n=int(by_key[k]["n"]))
        for k in by_key
    }
    ns = {v["n"] for v in points.values()}
    if len(ns) != 1:
        fail(f"routerbench CSV: strategies have different n {sorted(ns)}")
    rep = json.loads(p["routerbench_report"].read_text(encoding="utf-8"))
    ci = rep["bootstrap_ci"]
    est = {
        "saving": ci["saving_vs_strong"],
        "retention": ci["retention_vs_strong"],
        "dq_cost": ci["quality_delta_vs_cost_matched"],
        "dq_share": ci["quality_delta_vs_strong_share_matched"],
    }
    for name, e in est.items():
        if not (e["ci95_low"] <= e["point"] <= e["ci95_high"]):
            fail(f"bootstrap_ci.{name}: point outside its own CI — wrong keys?")
    runs = rep["runs"]
    # the CSV "lloom" row must be the P2 Frozen run (P0-2 erratum identity)
    p2run = runs.get(ROUTERBENCH_P2_RUN)
    if p2run is None:
        fail(f"test report has no run {ROUTERBENCH_P2_RUN!r}")
    tol = dict(q=5e-5, c=5e-7)
    if (abs(p2run["quality_mean"] - points[KEYS["p2"]]["quality"]) > tol["q"]
            or abs(p2run["cost_mean"] - points[KEYS["p2"]]["cost_usd"]) > tol["c"]):
        fail("CSV 'lloom' row does not match the lloom@softgate0 run in the frozen report")
    if points[KEYS["p2"]]["n"] != rep["n_test"]:
        fail("CSV n differs from the report's n_test")
    B = seed = None
    for note in rep.get("notes", []):
        m = re.search(r"B\s*=\s*(\d+)\D+?seed\s*=\s*(\d+)", note)
        if m:
            B, seed = int(m.group(1)), int(m.group(2))
            break
    if B is None:
        fail("could not read the bootstrap size / seed from the test report notes "
             "(expected a note like 'B=10000, seed=3407')")
    pool = set()
    for r in runs.values():
        pool |= set(r.get("selection_dist", {}))
    if pool != ROUTERBENCH_POOL:
        fail(f"model pool changed {sorted(pool)} — the footnote's pool label needs updating")

    a_key = KEYS["always_strong"]
    if CROSSHAIR_BASE == "json":
        as_cost, as_q = runs[a_key]["cost_mean"], runs[a_key]["quality_mean"]
    else:
        as_cost, as_q = points[a_key]["cost_usd"], points[a_key]["quality"]
    ch = dict(
        x_lo=as_cost * (1.0 - est["saving"]["ci95_high"]),   # more saving → lower cost
        x_hi=as_cost * (1.0 - est["saving"]["ci95_low"]),
        y_lo=as_q * est["retention"]["ci95_low"],
        y_hi=as_q * est["retention"]["ci95_high"],
    )
    p2 = points[KEYS["p2"]]
    if abs(1.0 - p2["cost_usd"] / as_cost - est["saving"]["point"]) > 5e-3:
        fail("saving point estimate is inconsistent with the plotted P2 / Always Strong costs")
    if not (ch["x_lo"] <= p2["cost_usd"] <= ch["x_hi"] and ch["y_lo"] <= p2["quality"] <= ch["y_hi"]):
        fail("the crosshair (relative to Always Strong) does not bracket P2 — check CROSSHAIR_BASE")
    bs = points[KEYS["best_single"]]
    return dict(
        points=points, n=ns.pop(), est=est, B=B, seed=seed, crosshair=ch,
        best_single_dominates=(bs["quality"] > p2["quality"] and bs["cost_usd"] < p2["cost_usd"]),
    )


def load_systembench(p: dict[str, Path]) -> dict:
    rows = read_csv(p["systembench_csv"])
    by_key = {r["key"]: r for r in rows}
    missing = [k for k, _, _ in SYSTEMBENCH_ROWS if k not in by_key]
    if missing:
        fail(f"systembench CSV lacks strategy key(s) {missing}")
    strat = {
        r["key"]: dict(
            n=int(r["n_workflows"]),
            completion=float(r["completion_proxy"]),
            q_node=float(r["q_node_mean"]),
            cost_usd=float(r["cost_per_workflow_usd"]),
            strong_share=float(r["strong_share"]),
            mean_ms=float(r["simulated_makespan_ms_mean"]),
            median_ms=float(r["simulated_makespan_ms_median"]),
            p90_ms=float(r["simulated_makespan_ms_p90"]),
        )
        for r in rows
    }
    rep = json.loads(p["systembench_report"].read_text(encoding="utf-8"))
    gain, boot = rep["routing_gain_b4_vs_b3"], rep["bootstrap_ci"]
    k_b3, k_b4 = SYSTEMBENCH_ROWS[1][0], SYSTEMBENCH_ROWS[2][0]
    b3_cost = strat[k_b3]["cost_usd"]
    whisker_m = (b3_cost * (1.0 + boot["routing_d_cost"]["ci95_low"]) * 1e3,
                 b3_cost * (1.0 + boot["routing_d_cost"]["ci95_high"]) * 1e3)
    if not (whisker_m[0] <= strat[k_b4]["cost_usd"] * 1e3 <= whisker_m[1]):
        fail("the B4 cost whisker (B3 × (1 + CI)) does not bracket B4's cost")
    man = json.loads(p["systembench_manifest"].read_text(encoding="utf-8"))
    return dict(
        strategies=strat,
        d_cost_pct=gain["d_cost_pct"],
        d_cost_ci=(boot["routing_d_cost"]["ci95_low"] * 100.0, boot["routing_d_cost"]["ci95_high"] * 100.0),
        whisker_m=whisker_m,
        d_quality_pp=gain["d_quality_pp"],
        d_completion=(boot["completion_delta_b4_vs_b3"]["point"] * 100.0,
                      boot["completion_delta_b4_vs_b3"]["ci95_low"] * 100.0,
                      boot["completion_delta_b4_vs_b3"]["ci95_high"] * 100.0),
        n_cases=rep["n_cases"], n_test=rep["n_test"],
        total_nodes=man["test_freeze"]["total_nodes"],
        B=boot["B"], seed=boot["seed"], unit=boot["unit"],
    )


def analyse_l1(rows: list[dict]) -> dict:
    """Winner agreement of the L1 matrix, recomputed from the cell-level jsonl.

    Rule (frozen): per (system_case_id, node_id, generation_profile) a node is scored
    only if all three tiers carry a non-null judge_score; winner = argmax judge_score,
    ties → lower cost_usd (then tier order, only to stay deterministic); agreement =
    share of nodes whose winner is identical under P1536 and P4096 (both scored).
    """
    rank = {t: i for i, t in enumerate(TIER_ORDER)}
    cells = defaultdict(dict)
    for r in rows:
        cells[(r["system_case_id"], r["node_id"], r["generation_profile"])][r["tier"]] = r
    winners, scored = {}, Counter()
    ties = 0
    for key, tiers in cells.items():
        if len(tiers) != 3:
            fail(f"L1 matrix: node {key} does not have exactly three tiers")
        if all(t.get("judge_score") is not None for t in tiers.values()):
            scored[key[2]] += 1
            top = max(t["judge_score"] for t in tiers.values())
            cands = [t for t in tiers.values() if t["judge_score"] == top]
            ties += len(cands) > 1
            best = min(cands, key=lambda t: (t["cost_usd"], rank[t["tier"]]))
            winners[key] = best["tier"]
    by_node = defaultdict(dict)
    for (case, node, prof), tier in winners.items():
        by_node[(case, node)][prof] = tier
    both = [v for v in by_node.values() if all(pr in v for pr in PROFILE_ORDER)]
    agree = sum(1 for v in both if v[PROFILE_ORDER[0]] == v[PROFILE_ORDER[1]])
    dist = {pr: Counter(t for (__, ___, p), t in winners.items() if p == pr) for pr in PROFILE_ORDER}
    return dict(
        n_cells=len(rows),
        n_nodes=len({(r["system_case_id"], r["node_id"]) for r in rows}),
        n_models=len({r["model"] for r in rows}),
        n_scored_cells=sum(r.get("judge_score") is not None for r in rows),
        n_truncated=sum(r.get("validity") == "truncated" for r in rows),
        judges=Counter(r["judge_model"] for r in rows),
        models_by_tier={t: Counter(r["model"] for r in rows if r["tier"] == t) for t in TIER_ORDER},
        scored=dict(scored),
        winners={pr: dict(dist[pr]) for pr in PROFILE_ORDER},
        agree=(agree, len(both)),
        score_ties=ties,
    )


def load_semantic(p: dict[str, Path]) -> dict:
    rows = read_csv(p["semantic_csv"])
    for r in rows:
        r["winners"] = ast.literal_eval(r["winner_distribution"])   # Python-dict-repr string
        r["n_cells"] = int(r["n_cells"])
        r["n_scored_nodes"] = int(r["n_scored_nodes"])
        r["truncated"] = int(r["truncated"])
        r["kind"] = "l1" if "L1 matrix" in r["source"] else "probe"
    by = {(r["kind"], r["profile"]): r for r in rows}
    need = {(k, pr) for k in ("l1", "probe") for pr in PROFILE_ORDER}
    if need - set(by):
        fail(f"semantic CSV lacks rows {sorted(need - set(by))}")
    probe = json.loads(p["probe_report"].read_text(encoding="utf-8"))
    with p["l1_matrix"].open(encoding="utf-8") as fh:
        l1 = analyse_l1([json.loads(line) for line in fh if line.strip()])
    # the jsonl-derived L1 facts must reproduce the frozen CSV rows
    for pr in PROFILE_ORDER:
        r = by[("l1", pr)]
        if sum(l1["winners"][pr].values()) != r["n_scored_nodes"]:
            fail(f"L1 {pr}: scored nodes from the jsonl disagree with the CSV")
        if {k: v for k, v in l1["winners"][pr].items() if v} != {k: v for k, v in r["winners"].items() if v}:
            fail(f"L1 {pr}: winner distribution recomputed from the jsonl differs from the CSV")
        if abs(l1["winners"][pr].get("weak", 0) + 0 - 0) < -1:  # pragma: no cover (placeholder guard)
            pass
        trunc = sum(1 for line in [] )
    return dict(rows=by, probe=probe, l1=l1)


# =============================================================================
# House style, dark edition
# =============================================================================
def apply_dark_house_style() -> None:
    mpl.rcParams.update({
        "font.family": list(FONT_STACK),          # concrete list → per-glyph fallback
        "font.size": TYPE["ticks"],
        "text.color": TEXT_SECONDARY,
        "figure.facecolor": BG, "savefig.facecolor": BG,
        "axes.facecolor": PANEL_FACE, "axes.edgecolor": SPINE, "axes.linewidth": 0.9,
        "axes.labelcolor": TEXT_SECONDARY, "axes.labelsize": TYPE["axis_label"],
        "axes.spines.top": False, "axes.spines.right": False,
        "axes.unicode_minus": True,
        "xtick.color": SPINE, "ytick.color": SPINE,
        "xtick.labelcolor": TEXT_SECONDARY, "ytick.labelcolor": TEXT_SECONDARY,
        "xtick.labelsize": TYPE["ticks"], "ytick.labelsize": TYPE["ticks"],
        "legend.frameon": False, "legend.fontsize": TYPE["annotation"],
        "hatch.linewidth": 0.8,
        "svg.fonttype": "none",                   # keep SVG text editable
        "svg.hashsalt": "lloom-render-figures-a",  # fixed id salt → reproducible SVG
        "pdf.fonttype": 42, "ps.fonttype": 42,
        "savefig.dpi": PNG_DPI,
    })


def new_figure(w: float, h: float) -> plt.Figure:
    return plt.figure(figsize=(w, h), dpi=100, facecolor=BG)


def add_axes_in(fig, left, bottom, width, height):
    """Axes positioned in inches (from the left / bottom edge of the canvas)."""
    W, H = fig.get_size_inches()
    return fig.add_axes([left / W, bottom / H, width / W, height / H])


def fig_text_in(fig, x, y_from_top, s, **kw):
    """Figure-level text positioned in inches (x from the left, y from the TOP)."""
    W, H = fig.get_size_inches()
    kw.setdefault("ha", "left")
    kw.setdefault("va", "center")
    kw.setdefault("color", TEXT_SECONDARY)
    return fig.text(x / W, 1.0 - y_from_top / H, s, **kw)


def axes_top_for(n_sub_lines: int) -> float:
    return Y_PANEL_TITLE + 0.26 + SUB_LINE_PITCH * n_sub_lines


def draw_header(fig, title: str, badge: str | None = None) -> None:
    W, H = fig.get_size_inches()
    fig_text_in(fig, MARGIN_L, Y_TITLE, title, fontsize=TYPE["title"], fontweight="bold", color=TEXT_PRIMARY)
    y = 1.0 - Y_RULE / H
    fig.add_artist(Line2D([MARGIN_L / W, (W - MARGIN_R) / W], [y, y], transform=fig.transFigure,
                          color=SPINE, lw=0.9))
    if badge:
        fig_text_in(fig, W - MARGIN_R, Y_TITLE, badge, ha="right", fontsize=TYPE["annotation"],
                    color=TEXT_PRIMARY,
                    bbox=dict(boxstyle="round,pad=0.42", facecolor=to_rgba("#ffffff", 0.06),
                              edgecolor=TEXT_SECONDARY, linewidth=0.9))


def panel_header(fig, x_in, title: str, lines=()) -> None:
    """Bold panel title plus sub-lines given as (text, size_key, colour)."""
    fig_text_in(fig, x_in, Y_PANEL_TITLE, title, fontsize=TYPE["panel_title"], fontweight="bold",
                color=TEXT_PRIMARY)
    for i, (text, size_key, colour) in enumerate(lines):
        fig_text_in(fig, x_in, Y_PANEL_TITLE + 0.26 + SUB_LINE_PITCH * i, text,
                    fontsize=TYPE[size_key], color=colour)


def style_axis(ax, grid="y") -> None:
    ax.set_facecolor(PANEL_FACE)
    ax.spines["top"].set_visible(False)
    ax.spines["right"].set_visible(False)
    for side in ("left", "bottom"):
        ax.spines[side].set_color(SPINE)
        ax.spines[side].set_linewidth(0.9)
    ax.tick_params(axis="both", which="major", colors=SPINE, labelcolor=TEXT_SECONDARY,
                   labelsize=TYPE["ticks"], length=3.5, width=0.8, pad=3.5)
    ax.tick_params(axis="both", which="minor", colors=SPINE, length=2.0, width=0.7)
    ax.set_axisbelow(True)
    for g in ("x", "y"):
        ax.grid(grid in ("both", g), axis=g, color=GRID, linewidth=0.8)


def inch_per_unit(ax) -> tuple[float, float]:
    """Data units → inches for the current x / y limits."""
    W, H = ax.get_figure().get_size_inches()
    pos = ax.get_position()
    (x0, x1), (y0, y1) = ax.get_xlim(), ax.get_ylim()
    return pos.width * W / (x1 - x0), pos.height * H / (y1 - y0)


def points_transform(ax, x, y, radius_pt):
    """Unit circle → a circle of `radius_pt` points centred on data point (x, y); dpi-independent."""
    fig = ax.get_figure()
    cx, cy = (ax.transData + fig.dpi_scale_trans.inverted()).transform((x, y))
    return transforms.Affine2D().scale(radius_pt / 72.0).translate(cx, cy) + fig.dpi_scale_trans


def hollow_marker(ax, x, y, edge, size=9.5, dashed=False, z=5) -> None:
    """Hollow marker (canvas-coloured interior). `dashed` needs a patch: markers cannot have dashed edges."""
    if dashed:
        ax.add_patch(patches.Circle((0, 0), 1.0, transform=points_transform(ax, x, y, size / 2.0),
                                    facecolor=BG, edgecolor=edge, linewidth=1.4,
                                    linestyle=(0, (2.2, 1.5)), zorder=z))
    else:
        ax.plot([x], [y], marker="o", ms=size, mfc=BG, mec=edge, mew=1.6, ls="none", zorder=z)


def hero_marker(ax, x, y, colour, z=6) -> None:
    """Larger filled marker with a subtle outer ring; the opaque mid-ring masks the crosshair."""
    ax.plot([x], [y], marker="o", ms=21, mfc="none", mec=colour, mew=1.0, alpha=0.5, ls="none", zorder=z)
    ax.plot([x], [y], marker="o", ms=16.5, mfc=PANEL_FACE, mec="none", ls="none", zorder=z + 0.1)
    ax.plot([x], [y], marker="o", ms=11.5, mfc=colour, mec=PANEL_FACE, mew=1.0, ls="none", zorder=z + 0.2)


# ---- text measurement (footnote wrapping, right-aligned composite labels) --------
_MEASURE: plt.Figure | None = None


def text_width_in(s: str, fontsize: float, weight="normal") -> float:
    global _MEASURE
    if _MEASURE is None:
        _MEASURE = plt.figure(figsize=(2, 2), dpi=72)   # 1 px = 1 pt
        _MEASURE.canvas.draw()
    t = _MEASURE.text(0, 0, s, fontsize=fontsize, fontweight=weight)
    w = t.get_window_extent(renderer=_MEASURE.canvas.get_renderer()).width / 72.0
    t.remove()
    return w


def word_wrap_measured(text: str, max_w_in: float, fontsize: float) -> list[str]:
    words, lines, cur = text.split(" "), [], ""
    for w in words:
        cand = f"{cur} {w}" if cur else w
        if cur and text_width_in(cand, fontsize) > max_w_in:
            lines.append(cur)
            cur = w
        else:
            cur = cand
    if cur:
        lines.append(cur)
    return lines


def pack_segments(segments, max_w_in: float, fontsize: float) -> list[str]:
    """Greedy line packing of [(text, separator_that_follows), ...]; a separator is dropped at a line break."""
    lines, cur = [], ""
    for text, sep in segments:
        cand = f"{cur}{sep}{text}" if cur else text
        if cur and text_width_in(cand, fontsize) > max_w_in:
            lines.append(cur)
            cur = text
        else:
            cur = cand
    if cur:
        lines.append(cur)
    out = []
    for ln in lines:
        if text_width_in(ln, fontsize) <= max_w_in:
            out.append(ln)
        else:
            out.extend(word_wrap_measured(ln, max_w_in, fontsize))
    return out


def draw_footnote(fig, segments, max_lines: int) -> list[str]:
    W, H = fig.get_size_inches()
    lines = pack_segments(segments, W - MARGIN_L - MARGIN_R, TYPE["footnote"])
    if len(lines) > max_lines:
        fail(f"footnote needs {len(lines)} lines but only {max_lines} are reserved:\n  "
             + "\n  ".join(lines))
    for i, line in enumerate(reversed(lines)):
        fig_text_in(fig, MARGIN_L, H - FOOTNOTE_BOTTOM - i * FOOTNOTE_PITCH, line,
                    fontsize=TYPE["footnote"], color=TEXT_MUTED)
    return lines


# ---- export + layout audit -------------------------------------------------------
def export(fig, stem: str) -> list[Path]:
    base = OUT_DIR / stem
    written = []
    fig.savefig(base.with_suffix(".png"), dpi=PNG_DPI, facecolor=BG, edgecolor="none")
    written.append(base.with_suffix(".png"))
    fig.savefig(base.with_suffix(".svg"), facecolor=BG, edgecolor="none",
                metadata={"Date": None, "Title": stem, "Creator": "render_figures_a.py"})
    written.append(base.with_suffix(".svg"))
    fig.savefig(base.with_suffix(".pdf"), facecolor=BG, edgecolor="none",
                metadata={"CreationDate": None, "ModDate": None, "Title": stem,
                          "Creator": "render_figures_a.py"})
    written.append(base.with_suffix(".pdf"))
    return written


def audit_layout(fig, name: str) -> list[str]:
    """Best-effort audit: text leaving the canvas or overlapping other text (in inch space)."""
    old_dpi = fig.get_dpi()
    fig.set_dpi(200)
    fig.canvas.draw()
    r = fig.canvas.get_renderer()
    W, H = fig.bbox.width, fig.bbox.height
    tol = 200 / 72.0 * 0.9                       # ~0.9 pt of slack for font-metric padding
    items = []
    for t in fig.findobj(mtext.Text):
        if not (t.get_visible() and t.get_text().strip()):
            continue
        if t.get_figure() is not fig:
            continue
        items.append((t.get_text().replace("\n", " / "), t.get_window_extent(r)))
    problems = []
    for s, bb in items:
        if bb.x0 < -tol or bb.y0 < -tol or bb.x1 > W + tol or bb.y1 > H + tol:
            problems.append(f"text outside canvas: {s!r}")
    for i in range(len(items)):
        for j in range(i + 1, len(items)):
            a, b = items[i][1], items[j][1]
            if (a.x0 + tol < b.x1 and b.x0 + tol < a.x1 and a.y0 + tol < b.y1 and b.y0 + tol < a.y1):
                problems.append(f"text overlap: {items[i][0]!r} <> {items[j][0]!r}")
    for lg in fig.findobj(mtext.Text.__mro__[0].__class__ if False else mpl.legend.Legend):
        if lg.get_visible() and fig.bbox.overlaps(...) if False else False:
            pass
    fig.set_dpi(old_dpi)
    print(f"[layout audit] {name}: {len(items)} text items, {len(problems)} problem(s)")
    for pr in problems:
        print("    -", pr)
    return problems


# =============================================================================
# Figure 1 — RouterBench v0.2: quality–cost plane + frozen bootstrap CIs
# =============================================================================
def _forest_xlim(estimates, ref):
    los = [e["ci95_low"] for e in estimates]
    his = [e["ci95_high"] for e in estimates]
    if ref <= min(los) or ref >= max(his):      # reference outside the interval(s): pin it to one edge
        lo, hi = min([ref, *los]), max([ref, *his])
        span = hi - lo
        return (lo - 0.035 * span, hi + 0.10 * span)
    half = 1.6 * max(max(his) - ref, ref - min(los))
    return (ref - half, ref + half)


def _forest_row(fig, left, width, top, height, label, est, ref, kind, xlim, tick):
    """One forest row: header (label … point [lo, hi]) above a mini axis with its reference line."""
    scale, nd = {"pct": (100.0, 2), "ratio": (1.0, 4), "pp": (100.0, 2)}[kind]
    pt, lo, hi = (est[k] * scale for k in ("point", "ci95_low", "ci95_high"))
    y = top + 0.14
    ci_txt = f"[{lo:.{nd}f}, {hi:.{nd}f}]"
    fig_text_in(fig, left, y, label, fontsize=TYPE["ticks"], color=TEXT_SECONDARY)
    fig_text_in(fig, left + width, y, ci_txt, ha="right", fontsize=TYPE["ticks"], color=TEXT_SECONDARY)
    x_pt = left + width - text_width_in(ci_txt, TYPE["ticks"]) - 0.07
    fig_text_in(fig, x_pt, y, f"{pt:.{nd}f}", ha="right", fontsize=TYPE["ticks"],
                color=TEXT_PRIMARY, fontweight="bold")

    ax = add_axes_in(fig, left, fig.get_size_inches()[1] - (top + 0.36 + 0.40), width, 0.40)
    ax.set_xlim(*xlim)
    ax.set_ylim(0, 1)
    ax.set_facecolor(PANEL_FACE)
    for sp in ax.spines.values():
        sp.set_visible(False)
    ax.spines["bottom"].set_visible(True)
    ax.spines["bottom"].set_color(SPINE)
    ax.spines["bottom"].set_linewidth(0.9)
    ax.set_yticks([])
    ax.xaxis.set_major_locator(MultipleLocator(tick))
    ax.xaxis.set_minor_locator(NullLocator())
    ax.xaxis.set_major_formatter(FuncFormatter(lambda v, _: um(f"{v * scale:.{nd}f}")))
    ax.tick_params(axis="x", colors=SPINE, labelcolor=TEXT_SECONDARY, labelsize=TYPE["ticks"],
                   length=3, width=0.8, pad=3)
    ax.axvline(ref, color=TEXT_SECONDARY, lw=1.0, ls=(0, (3, 3)), zorder=2)
    ax.plot([lo / scale, hi / scale], [0.58, 0.58], color=STRATEGY["p2"], lw=2.4,
            solid_capstyle="butt", zorder=4)
    ax.vlines([lo / scale, hi / scale], 0.40, 0.76, color=STRATEGY["p2"], lw=1.5, zorder=4)
    ax.plot([pt / scale], [0.58], marker="o", ms=6.5, mfc=STRATEGY["p2"], mec=PANEL_FACE, mew=1.2,
            ls="none", zorder=5)
    inside = est["ci95_low"] <= ref <= est["ci95_high"]
    note = f"CI includes {um(f'{ref * scale:.{nd}f}')}" if inside else f"CI excludes {um(f'{ref * scale:.{nd}f}')}"
    fig_text_in(fig, left + width, top + height - 0.11, note, ha="right", fontsize=TYPE["footnote"],
                color=TEXT_SECONDARY)


def figure_routerbench(d: dict) -> plt.Figure:
    W, H = FIG1_SIZE
    fig = new_figure(W, H)
    P, est, S = d["points"], d["est"], STRATEGY
    cost_m = {k: v["cost_usd"] * 1e3 for k, v in P.items()}      # USD → m$ (milli-USD)
    qual = {k: v["quality"] for k, v in P.items()}
    real = [k for k in P if k != KEYS["oracle"]]
    xs, ys = [cost_m[k] for k in real], [qual[k] for k in real]
    xr, yr = max(xs) - min(xs), max(ys) - min(ys)
    xlim = (min(xs) - FIG1_X_PAD[0] * xr, max(xs) + FIG1_X_PAD[1] * xr)
    ylim = (min(ys) - FIG1_Y_PAD[0] * yr, max(ys) + FIG1_Y_PAD[1] * yr)
    ch = d["crosshair"]
    k_p2, k_bs, k_as = KEYS["p2"], KEYS["best_single"], KEYS["always_strong"]
    x_p2, y_p2 = cost_m[k_p2], qual[k_p2]

    draw_header(fig, f"RouterBench v0.2 — quality–cost trade-offs on the frozen test set "
                     f"(n = {d['n']:,})")

    # ------------------------------ Panel A -----------------------------------
    A = FIG1_PANEL_A
    ax = add_axes_in(fig, A["left"], H - A["top"] - A["height"], A["width"], A["height"])
    ax.set_xlim(*xlim)
    ax.set_ylim(*ylim)
    style_axis(ax, grid="both")
    ax.xaxis.set_major_locator(MultipleLocator(0.05))
    ax.xaxis.set_minor_locator(MultipleLocator(0.025))
    ax.yaxis.set_major_locator(MultipleLocator(0.01))
    ax.yaxis.set_minor_locator(MultipleLocator(0.005))
    ax.xaxis.set_major_formatter(FuncFormatter(lambda v, _: f"{v:.2f}"))
    ax.yaxis.set_major_formatter(FuncFormatter(lambda v, _: f"{v:.3f}"))
    ax.set_xlabel("Cost per query (m\\$ = milli-USD)", labelpad=6)
    ax.set_ylabel("Quality (mean)", labelpad=6)
    panel_header(fig, MARGIN_L, "A · Quality–cost plane — the five deployable strategies (zoomed)")

    # inset: all six strategies for global context (Oracle would otherwise stretch the axes)
    I = FIG1_INSET
    ins = ax.inset_axes([I["left"] / A["width"], I["bottom"] / A["height"],
                         I["width"] / A["width"], I["height"] / A["height"]])
    all_x, all_y = [cost_m[k] for k in P], [qual[k] for k in P]
    ins.set_xlim(0.0, max(all_x) * 1.06)
    ins.set_ylim(min(all_y) - 0.12 * (max(all_y) - min(all_y)), max(all_y) + 0.06 * (max(all_y) - min(all_y)))
    ins.set_facecolor(BG)
    for sp in ins.spines.values():
        sp.set_color(SPINE)
        sp.set_linewidth(0.8)
    ins.tick_params(labelsize=TYPE["footnote"], colors=SPINE, labelcolor=TEXT_SECONDARY,
                    length=2.5, width=0.7, pad=2)
    ins.xaxis.set_major_locator(MultipleLocator(0.25))
    ins.yaxis.set_major_locator(MultipleLocator(0.05))
    ins.xaxis.set_major_formatter(FuncFormatter(lambda v, _: f"{v:.2f}"))
    ins.yaxis.set_major_formatter(FuncFormatter(lambda v, _: f"{v:.2f}"))
    for k in real:
        col = S[ROLE_OF_KEY[k]]
        if k == k_p2:
            ins.plot([cost_m[k]], [qual[k]], marker="o", ms=8, mfc="none", mec=col, mew=0.9, alpha=0.6, ls="none")
            ins.plot([cost_m[k]], [qual[k]], marker="o", ms=5, mfc=col, mec=BG, mew=0.6, ls="none")
        else:
            ins.plot([cost_m[k]], [qual[k]], marker="o", ms=4.6, mfc=col, mec=BG, mew=0.5, ls="none")
    k_or = KEYS["oracle"]
    ins.add_patch(patches.Circle((0, 0), 1.0, transform=points_transform(ins, cost_m[k_or], qual[k_or], 5.0),
                                 facecolor=BG, edgecolor=S["oracle"], linewidth=1.3,
                                 linestyle=(0, (2.0, 1.3)), zorder=5))
    ins.add_patch(patches.Rectangle((xlim[0], ylim[0]), xlim[1] - xlim[0], ylim[1] - ylim[0],
                                    fill=False, ec=TEXT_SECONDARY, lw=0.8, ls=(0, (3, 2)), zorder=6))
    ins.text(cost_m[k_or] + 0.03 * (ins.get_xlim()[1] - ins.get_xlim()[0]), qual[k_or], "Oracle",
             ha="left", va="center", fontsize=TYPE["footnote"], color=TEXT_SECONDARY)
    ins.text(xlim[1], ylim[1] + 0.012 * (ins.get_ylim()[1] - ins.get_ylim()[0]), "main panel",
             ha="right", va="bottom", fontsize=TYPE["footnote"], color=TEXT_SECONDARY)
    cap_y = I["bottom"] + I["height"]
    fig_text_in(fig, A["left"] + I["left"], A["top"] + A["height"] - cap_y - 0.085,
                "All six strategies — global view; dashed box = zoom shown in the main panel",
                fontsize=TYPE["footnote"], color=TEXT_SECONDARY)
    fig_text_in(fig, A["left"] + I["left"], A["top"] + A["height"] - cap_y - 0.225,
                f"Oracle: hindsight upper bound, not deployable "
                f"(Q {qual[k_or]:.4f} at {cost_m[k_or]:.3f} m\\$)",
                fontsize=TYPE["footnote"], color=TEXT_SECONDARY)
    del all_x

    # markers: controls hollow + dimmer, baselines filled, P2 hero with crosshair
    for k in (KEYS["cost_matched_random"], KEYS["strong_share_matched_random"]):
        hollow_marker(ax, cost_m[k], qual[k], S[ROLE_OF_KEY[k]], size=9.5)
    hollow_marker(ax, cost_m[k_or], qual[k_or], S["oracle"], size=10, dashed=True)
    for k in (k_as, k_bs):
        ax.plot([cost_m[k]], [qual[k]], marker="o", ms=10.5, mfc=S[ROLE_OF_KEY[k]], mec=PANEL_FACE,
                mew=1.0, ls="none", zorder=5)
    sx, sy = inch_per_unit(ax)
    cap = 4.5 / 72.0                                  # whisker caps: 4.5 pt
    ax.plot([ch["x_lo"], ch["x_hi"]], [y_p2, y_p2], color=S["p2"], lw=1.5, solid_capstyle="butt", zorder=4)
    ax.vlines([ch["x_lo"], ch["x_hi"]], y_p2 - cap / sy, y_p2 + cap / sy, color=S["p2"], lw=1.5, zorder=4)
    ax.plot([x_p2, x_p2], [ch["y_lo"], ch["y_hi"]], color=S["p2"], lw=1.5, solid_capstyle="butt", zorder=4)
    ax.hlines([ch["y_lo"], ch["y_hi"]], x_p2 - cap / sx, x_p2 + cap / sx, color=S["p2"], lw=1.5, zorder=4)

    # dominance arrow Best Single → P2 (drawn in display space; negative rad bows it upward)
    if d["best_single_dominates"]:
        ax.add_patch(patches.FancyArrowPatch(
            (cost_m[k_bs], qual[k_bs]), (x_p2, y_p2),
            connectionstyle="arc3,rad=-0.22", arrowstyle="-|>,head_length=5.5,head_width=2.6",
            mutation_scale=1, linewidth=1.5, linestyle=(0, (4, 2.5)), color=S["best_single"],
            shrinkA=10, shrinkB=15, zorder=4.5))
        ax.text(cost_m[k_bs] + 0.22 * xr, qual[k_bs] + 0.072 * yr,
                "Best Single dominates P2 on point estimates\n(higher quality, lower cost)",
                ha="left", va="bottom", fontsize=TYPE["annotation"], color=TEXT_SECONDARY, linespacing=1.4)
    hero_marker(ax, x_p2, y_p2, S["p2"])

    # direct labels
    lab = dict(fontsize=TYPE["ticks"], color=TEXT_SECONDARY)
    ax.annotate(P[k_bs]["label"], (cost_m[k_bs], qual[k_bs]), xytext=(0, 11), textcoords="offset points",
                ha="center", va="bottom", **lab)
    ax.annotate(P[k_as]["label"], (cost_m[k_as], qual[k_as]), xytext=(-3, 11), textcoords="offset points",
                ha="center", va="bottom", **lab)
    dx_hi = (ch["x_hi"] - x_p2) * sx * 72.0           # P2 centre → right whisker cap, in points
    ax.annotate(P[k_p2]["label"], (x_p2, y_p2), xytext=(dx_hi + 6, 0), textcoords="offset points",
                ha="left", va="center", fontsize=TYPE["ticks"], color=TEXT_PRIMARY, fontweight="bold")
    ax.annotate(f"95% CI vs Always Strong (paired bootstrap, B = {d['B']:,})",
                (x_p2, y_p2), xytext=(dx_hi, -((y_p2 - ch["y_lo"]) * sy * 72.0 + 9)), textcoords="offset points",
                ha="right", va="top", fontsize=TYPE["annotation"], color=TEXT_SECONDARY)
    for k in (KEYS["cost_matched_random"], KEYS["strong_share_matched_random"]):
        ax.annotate(P[k]["label"], (cost_m[k], qual[k]), xytext=(0, -11), textcoords="offset points",
                    ha="center", va="top", **lab)
        ax.annotate("control", (cost_m[k], qual[k]), xytext=(0, -25), textcoords="offset points",
                    ha="center", va="top", fontsize=TYPE["footnote"], color=TEXT_MUTED)

    # ------------------------------ Panel B -----------------------------------
    B = FIG1_PANEL_B
    panel_header(fig, B["left"], "B · P2 vs baselines — frozen bootstrap 95% CIs")
    pp_xlim = _forest_xlim([est["dq_cost"], est["dq_share"]], 0.0)
    rows = [
        ("Cost saving vs Always Strong (%)", est["saving"], 0.0, "pct", _forest_xlim([est["saving"]], 0.0), 0.05),
        ("Quality retention vs Always Strong (ratio)", est["retention"], 1.0, "ratio",
         _forest_xlim([est["retention"]], 1.0), 0.005),
        ("ΔQuality vs cost-matched random (pp)", est["dq_cost"], 0.0, "pp", pp_xlim, 0.01),
        ("ΔQuality vs strong-share-matched random (pp)", est["dq_share"], 0.0, "pp", pp_xlim, 0.01),
    ]
    row_h = B["height"] / len(rows)
    for i, (label, e, ref, kind, xl, tick) in enumerate(rows):
        _forest_row(fig, B["left"], B["width"], B["top"] + i * row_h, row_h, label, e, ref, kind, xl, tick)

    # ------------------------------ footnote ----------------------------------
    saves = est["saving"]["ci95_low"] > 0
    beats = est["dq_cost"]["ci95_low"] > 0 and est["dq_share"]["ci95_low"] > 0
    claims = []
    if saves:
        claims.append("P2 saves cost vs Always Strong")
    if beats:
        claims.append(f"beats both matched-random controls")
    head = " and ".join(claims) if claims else "P2's advantages over the baselines are not all significant"
    tail = ("; it does NOT beat Best Single on point estimates" if d["best_single_dominates"]
            else "; it is not dominated by Best Single")
    draw_footnote(fig, [
        ("Frozen test split", " · "),
        ("pool R7 (deephermes / r1-distill / intern-s1-mini)", " · "),
        ("policy P2_softgate0 = run lloom@softgate0", " · "),
        (f"instance-level paired bootstrap, B = {d['B']:,}, seed {d['seed']}", " · "),
        ("cost = source-reported USD per query", ". "),
        (head + tail, ""),
    ], max_lines=2)
    return fig


# =============================================================================
# Figure 2 — SystemBench v0.1: routing effect + scheduling effect
# =============================================================================
def figure_systembench(d: dict) -> plt.Figure:
    W, H = FIG2_SIZE
    fig = new_figure(W, H)
    S = STRATEGY
    St = d["strategies"]
    cost_m = {k: v["cost_usd"] * 1e3 for k, v in St.items()}
    draw_header(fig, "SystemBench v0.1 — routing and scheduling effects in frozen workflow composition")
    k_b2, k_b3, k_b4, k_o1 = (k for k, _, _ in SYSTEMBENCH_ROWS)
    n_rows = len(SYSTEMBENCH_ROWS)
    ylim = FIG2_ROW_YLIM

    # ------------------------------ Panel A -----------------------------------
    A = FIG2_PANEL_A
    axA = add_axes_in(fig, A["left"], H - A["top"] - A["height"], A["width"], A["height"])
    zone = max(cost_m[k] for k in St) * 1.14         # room for the bar + its value label
    sep, col_w = zone + 0.12, 1.0
    cols = (sep + 0.08 + col_w / 2, sep + 0.08 + col_w * 1.5)
    axA.set_xlim(0.0, sep + 0.08 + col_w * 2.0 + 0.06)
    axA.set_ylim(*ylim)
    style_axis(axA, grid="none")
    axA.xaxis.set_major_locator(MultipleLocator(1.0))
    axA.spines["bottom"].set_bounds(0.0, zone)
    axA.set_xlabel("Cost per workflow (m\\$ = milli-USD)", labelpad=6)
    axA.set_yticks([n_rows - 1 - i for i in range(n_rows)])
    axA.set_yticklabels([St[k].get("label", by) if False else by for k, __, by in SYSTEMBENCH_ROWS])
    for sp in ("left", "bottom"):
        pass
    axA.spines["left"].set_visible(False)
    axA.tick_params(axis="y", length=0)
    # table columns
    axA.plot([sep, sep], [ylim[0] + 0.05, ylim[1] - 0.50], color=SPINE, lw=0.9, clip_on=False, zorder=2)
    heads = (("completion", "proxy"), ("mean node", "quality (Q_node)"))
    for cx, (h1, h2) in zip(cols, heads):
        axA.text(cx, n_rows - 1 + 0.95, h1, ha="center", va="center", fontsize=TYPE["annotation"], color=TEXT_SECONDARY)
        axA.text(cx, n_rows - 1 + 0.70, h2, ha="center", va="center", fontsize=TYPE["annotation"], color=TEXT_SECONDARY)
    for i, (k, role, tag) in enumerate(SYSTEMBENCH_ROWS):
        y = n_rows - 1 - i
        s = St[k]
        if role == "oracle":
            axA.barh(y, cost_m[k], height=0.5, facecolor=to_rgba(S["oracle"], 0.10),
                     edgecolor=S["oracle"], linewidth=1.3, hatch="////", zorder=3)
        else:
            axA.barh(y, cost_m[k], height=0.5, color=S[role], edgecolor="none", zorder=3)
        # value label: beyond the whisker's upper end for B4
        end = cost_m[k]
        if k == k_b4:
            lo_m, hi_m = d["whisker_m"]
            end = hi_m
            axA.plot([lo_m, hi_m], [y, y], color=TEXT_PRIMARY, lw=1.7, solid_capstyle="butt", zorder=6)
            axA.vlines([lo_m, hi_m], y - 0.17, y + 0.17, color=TEXT_PRIMARY, lw=1.5, zorder=6)
        axA.text(end + 0.07, y, f"{cost_m[k]:.2f}", ha="left", va="center",
                 fontsize=TYPE["ticks"], color=TEXT_PRIMARY)
        axA.text(cols[0], y, f"{s['completion'] * 100:.1f}%", ha="center", va="center",
                 fontsize=TYPE["ticks"], color=TEXT_PRIMARY)
        axA.text(cols[1], y, f"{s['q_node']:.4f}", ha="center", va="center",
                 fontsize=TYPE["ticks"], color=TEXT_PRIMARY)
    axA.text(cost_m[k_o1] + 0.60, 0, ORACLE_BAR_LABEL, ha="left", va="center",
             fontsize=TYPE["annotation"], color=TEXT_SECONDARY)

    d_c = d["d_completion"]
    if d["d_quality_pp"] == 0 and d_c[0] == 0:
        line1 = "completion proxy unchanged → routing changes cost, not quality"
    else:
        line1 = f"Δ completion (B4 − B3) {um(f'{d_c[0]:+.1f}')} pp · Δ Q_node {um(f'{d['d_quality_pp']:+.4f}')}"
    line2 = (f"whisker = 95% CI of B4's cost change vs B3: {um(f'{d['d_cost_pct']:.2f}')}% "
             f"[{um(f'{d['d_cost_ci'][0]:.2f}')}%, {um(f'{d['d_cost_ci'][1]:.2f}')}%]")
    if SHOW_COMPLETION_DELTA_CI:
        line2 += (f" · Δ completion (B4 − B3) {um(f'{d_c[0]:+.2f}')} pp "
                  f"[{um(f'{d_c[1]:+.2f}')}, {um(f'{d_c[2]:+.2f}')}]")
    panel_header(fig, MARGIN_L, "A · Routing effect (B3 → B4) — cost per workflow", [
        (line1, "annotation", TEXT_SECONDARY),
        (line2, "footnote", TEXT_SECONDARY),
    ])

    # ------------------------------ Panel B -----------------------------------
    B = FIG2_PANEL_B
    axB = add_axes_in(fig, B["left"], H - B["top"] - B["height"], B["width"], B["height"])
    xmax = 1.2 * max(v["p90_ms"] for v in St.values())
    axB.set_xlim(0.0, xmax)
    axB.set_ylim(*ylim)
    style_axis(axB, grid="x")
    axB.xaxis.set_major_locator(MultipleLocator(1000))
    axB.xaxis.set_minor_locator(MultipleLocator(500))
    axB.set_xlabel("Simulated makespan (ms) — duration-profile emulation, NOT wall-clock", labelpad=6)
    axB.set_yticks([n_rows - 1 - i for i in range(n_rows)])
    axB.set_yticklabels([by for _, _, by in SYSTEMBENCH_ROWS])
    axB.tick_params(axis="y", length=0)
    for i, (k, role, _) in enumerate(SYSTEMBENCH_ROWS):
        y = n_rows - 1 - i
        s = St[k]
        med, mean, p90 = s["median_ms"], s["mean_ms"], s["p90_ms"]
        col = S[role]
        if p90 - med > 0:
            axB.plot([med, p90], [y, y], color=col, lw=2.4, solid_capstyle="butt", zorder=4)
            axB.vlines(p90, y - 0.16, y + 0.16, color=col, lw=1.6, zorder=4)
            axB.text((med + p90) / 2, y + 0.34,
                     f"median {med:,.0f} · mean {mean:,.1f} · p90 {p90:,.0f} ms",
                     ha="center", va="bottom", fontsize=TYPE["annotation"], color=TEXT_SECONDARY)
        else:
            axB.text(med + 0.05 * xmax, y, f"median = mean = p90 = {med:,.0f} ms",
                     ha="left", va="center", fontsize=TYPE["annotation"], color=TEXT_SECONDARY)
        if role == "oracle":
            hollow_marker(axB, med, y, col, size=9.5, z=6)
        else:
            axB.plot([med], [y], marker="o", ms=9.5, mfc=col, mec=PANEL_FACE, mew=1.2, ls="none", zorder=6)
        if abs(mean - med) > 0:
            axB.vlines(mean, y - 0.21, y + 0.21, color=TEXT_PRIMARY, lw=1.3, zorder=7)

    m2, m3 = St[k_b2], St[k_b3]
    panel_header(fig, B["left"] - 0.75, "B · Scheduling effect (B2 → B3) — simulated makespan", [
        (f"mean {m2['mean_ms']:,.1f} → {m3['mean_ms']:,.0f} ms · median {m2['median_ms']:,.0f} → "
         f"{m3['median_ms']:,.0f} ms · p90 {m2['p90_ms']:,.0f} → {m3['p90_ms']:,.0f} ms",
         "annotation", TEXT_SECONDARY),
        ("marker = median · whisker = p90 · thin tick = mean · duration-profile emulation, NOT wall-clock",
         "footnote", TEXT_SECONDARY),
    ])

    draw_footnote(fig, [
        (f"{d['n_cases']} cases (test {d['n_test']}) / {d['total_nodes']} nodes", " · "),
        ("L1 frozen outcome replay (no new inference)", " · "),
        ("makespan = completion_tokens × 2 ms simulated duration profile, NOT wall-clock", " · "),
        (f"workflow-group paired bootstrap, unit = system_case, B = {fmt_k(d['B'])}, seed {d['seed']}", ""),
    ], max_lines=2)
    return fig


# =============================================================================
# Figure 3 — Semantic protocol sensitivity (exploratory)
# =============================================================================
def figure_semantic(d: dict) -> plt.Figure:
    W, H = FIG3_SIZE
    fig = new_figure(W, H)
    rows, probe, l1 = d["rows"], d["probe"], d["l1"]
    bottom = H - FIG3_AXES_TOP - FIG3_AXES_H
    draw_header(fig, "Semantic protocol sensitivity — output budget changes who wins",
                badge="E X P L O R A T O R Y")

    n_probe = max(rows[("probe", pr)]["n_scored_nodes"] for pr in PROFILE_ORDER)
    n_l1 = l1["n_nodes"]
    groups = ((("probe", n_probe), FIG3_GROUP_CENTRES[0]), (("l1", n_l1), FIG3_GROUP_CENTRES[1]))
    tokens = {pr: f"{int(pr[1:]):,} tokens" for pr in PROFILE_ORDER}

    # ------------------------------ Panel A: slope chart ------------------------
    A = FIG3_PANEL_A
    axA = add_axes_in(fig, A["left"], bottom, A["width"], FIG3_AXES_H)
    tm = probe["tier_means"]
    style_axis(axA, grid="y")
    axA.set_xlim(-0.62, 1.62)
    axA.set_ylim(*FIG3_SLOPE_YLIM)
    axA.set_xticks([0, 1])
    axA.set_xticklabels([f"{pr}\n{tokens[pr]}" for pr in PROFILE_ORDER])
    axA.set_yticks(FIG3_SLOPE_YTICKS)
    axA.yaxis.set_major_formatter(FuncFormatter(lambda v, _: f"{v:.2f}"))
    axA.set_xlabel("Output budget (max_output_tokens)", labelpad=8)
    axA.set_ylabel("Mean judge score (controlled probe)", labelpad=6)
    for tier in TIER_ORDER:
        y0, y1 = tm[PROFILE_ORDER[0]][tier], tm[PROFILE_ORDER[1]][tier]
        axA.plot([0, 1], [y0, y1], color=TIER[tier], lw=2.3, marker="o", ms=7.5,
                 mec=PANEL_FACE, mew=1.2, zorder=4)
        axA.text(-0.09, y0, f"{tier} {y0:.3f}", ha="right", va="center",
                 fontsize=TYPE["ticks"], color=TIER[tier])
        axA.text(1.09, y1, f"{y1:.3f} {tier}", ha="left", va="center",
                 fontsize=TYPE["ticks"], color=TIER[tier])
    order = {pr: sorted(TIER_ORDER, key=lambda t: -tm[pr][t]) for pr in PROFILE_ORDER}
    if order[PROFILE_ORDER[0]] == order[PROFILE_ORDER[1]]:
        slope_note = "tier order is stable across output budgets"
    else:
        p0, p1 = PROFILE_ORDER
        drop = max(TIER_ORDER, key=lambda t: order[p0].index(t) - order[p1].index(t))  # hmm
        drop = min(TIER_ORDER, key=lambda t: (order[p1].index(t) - order[p0].index(t)))
        slope_note = (f"{drop} is {ordinal(order[p0].index(drop) + 1)} under {p0}, "
                      f"{ordinal(order[p1].index(drop) + 1)} under {p1}")
    panel_header(fig, MARGIN_L, "A · Controlled probe — tier mean score", [
        (f"n = {n_probe} nodes · {slope_note}", "annotation", TEXT_SECONDARY),
    ])

    # ------------------------------ Panel B: truncation ------------------------
    B = FIG3_PANEL_B
    axB = add_axes_in(fig, B["left"], bottom, B["width"], FIG3_AXES_H)
    style_axis(axB, grid="y")
    axB.set_xlim(*FIG3_XLIM)
    axB.set_ylim(*FIG3_RATE_YLIM)
    axB.set_yticks([0, 25, 50, 75, 100])
    axB.set_xlabel("")
    axB.set_ylabel("Truncated cells (%)", labelpad=6)
    axB.set_xticks([cx + s * FIG3_BAR_DX for __, cx in groups for s in (-1, 1)])
    axB.set_xticklabels(list(PROFILE_ORDER) * len(groups))
    axB.tick_params(axis="x", length=0)
    rates = {}
    for (kind, n_nodes), cx in groups:
        for sign, pr in zip((-1, 1), PROFILE_ORDER):
            r = rows[(kind, pr)]
            x = cx + sign * FIG3_BAR_DX
            rate = r["truncated"] / r["n_cells"] * 100.0
            rates[(kind, pr)] = rate
            axB.bar(x, rate, width=FIG3_BAR_W, color=PROFILE[pr], edgecolor=to_rgba("#ffffff", 0.28),
                    linewidth=0.8, zorder=3)
            axB.text(x, rate + 2.0, f"{rate:.1f}%", ha="center", va="bottom",
                     fontsize=TYPE["ticks"], color=TEXT_PRIMARY)
            axB.text(x, rate + 12.0, f"{r['truncated']} / {r['n_cells']} cells", ha="center", va="bottom",
                     fontsize=TYPE["footnote"], color=TEXT_SECONDARY)
        axB.text(cx, -0.118, f"{('probe' if kind == 'probe' else 'L1 matrix')} · {n_nodes} nodes",
                 transform=axB.get_xaxis_transform(), ha="center", va="center",
                 fontsize=TYPE["annotation"], color=TEXT_SECONDARY)
    p0, p1 = PROFILE_ORDER
    kinds = ["probe", "l1"]  # group kinds as used in the rates dict keys
    if all(rates[(k, p1)] < rates[(k, p0)] for k in kinds):
        trunc_note = f"{p1} truncates fewer cells than {p0} in both sources"
    else:
        trunc_note = " · ".join(f"{'probe' if k == 'probe' else 'L1 matrix'} {rates[(k, p0)]:.1f}% → "
                                f"{rates[(k, p1)]:.1f}%" for k in kinds)
    panel_header(fig, B["left"] - 0.80, "B · Truncation rate by output budget", [
        (trunc_note, "annotation", TEXT_SECONDARY),
    ])

    # ------------------------------ Panel C: winner distribution ---------------
    C = FIG3_PANEL_C
    axC = add_axes_in(fig, C["left"], bottom, C["width"], FIG3_AXES_H)
    style_axis(axC, grid="y")
    axC.set_xlim(*FIG3_XLIM)
    axC.set_ylim(*FIG3_RATE_YLIM)
    axC.set_yticks([0, 25, 50, 75, 100])
    axC.set_ylabel("Share of scored nodes (%)", labelpad=6)
    axC.set_xticks([cx + s * FIG3_BAR_DX for __, cx in groups for s in (-1, 1)])
    axC.set_xticklabels(list(PROFILE_ORDER) * len(groups))
    axC.tick_params(axis="x", length=0)
    for (kind, n_nodes), cx in groups:
        for sign, pr in zip((-1, 1), PROFILE_ORDER):
            r = rows[(kind, pr)]
            n = r["n_scored_nodes"]
            x = cx + sign * FIG3_BAR_DX
            base = 0.0
            for tier in TIER_ORDER:
                c = r["winners"].get(tier, 0)
                share = c / n * 100.0
                if share <= 0:
                    continue
                axC.bar(x, share, bottom=base, width=FIG3_BAR_W, color=TIER[tier],
                        edgecolor=PANEL_FACE, linewidth=0.8, zorder=3)
                if share >= 6.0:
                    axC.text(x, base + share / 2, f"{c}", ha="center", va="center",
                             fontsize=TYPE["ticks"], color=TEXT_ON_FILL, zorder=4)
                base += share
        axC.text(cx, -0.118, f"{('probe' if kind == 'probe' else 'L1 matrix')} · {n_nodes} nodes · {n} scored",
                 transform=axC.get_xaxis_transform(), ha="center", va="center",
                 fontsize=TYPE["annotation"], color=TEXT_SECONDARY)
    # agreement brackets
    wa = probe["winner_agreement"]
    n_sc = probe["n_scored"]
    agree_probe = (round(wa * n_sc), n_sc)
    if abs(wa - agree_probe[0] / n_sc) > 1e-3:
        fail(f"probe winner_agreement {wa} is not k/{n_sc}")
    agrees = {"probe": agree_probe, "l1": l1["agree"]}
    y_br = 106.0
    for (kind, _), cx in groups:
        k, n = agrees[kind]
        x0, x1 = cx - FIG3_BAR_DX - FIG3_BAR_W / 2, cx + FIG3_BAR_DX + FIG3_BAR_W / 2
        axC.plot([x0, x1], [y_br, y_br], color=TEXT_SECONDARY, lw=1.0, zorder=5)
        axC.vlines([x0, x1], y_br - 3.0, y_br, color=TEXT_SECONDARY, lw=1.0, zorder=5)
        axC.text(cx, y_br + 5.5, f"winner agreement {k}/{n} ({k / n * 100:.0f}%)", ha="center", va="center",
                 fontsize=TYPE["annotation"], color=TEXT_PRIMARY, zorder=5)
    handles = [patches.Patch(facecolor=TIER[t], edgecolor="none", label=t) for t in TIER_ORDER]
    axC.legend(handles=handles, ncol=3, loc="lower right", bbox_to_anchor=(1.0, 1.0),
               handlelength=1.1, handleheight=0.9, columnspacing=1.3, borderaxespad=0.0,
               borderpad=0.0, handletextpad=0.5)
    panel_header(fig, C["left"] - 0.75, "C · Winner by tier", [
        ("share of scored nodes · counts in bars · descriptive only", "annotation", TEXT_SECONDARY),
    ])

    # ------------------------------ footnote ----------------------------------
    mid_models = l1["models_by_tier"]["mid"]
    mid_now = max(mid_models, key=mid_models.get)
    mid_old = [m for m in mid_models if m != mid_now]
    judges = sorted(l1["judges"].items(), key=lambda kv: -kv[1])
    draw_footnote(fig, [
        (f"{PROFILE_ORDER[0]} = {tokens[PROFILE_ORDER[0]]} output budget", " · "),
        (f"{PROFILE_ORDER[1]} = {int(PROFILE_ORDER[1][1:]):,}", ". "),
        (f"Probe: {n_probe} nodes, {rows[('probe', PROFILE_ORDER[0])]['model_generations'].replace(' only', '')} pool only, "
         f"judge {re.sub(r'\(.*', '', rows[('probe', PROFILE_ORDER[0])]['judges'])}", ". "),
        (f"L1 matrix: {n_l1} independent nodes × {l1['n_models']} models × {len(PROFILE_ORDER)} profiles = "
         f"{l1['n_cells']} cells, {l1['n_scored_cells']} scored, {l1['n_truncated']} truncated", "; "),
        (f"mid tier = {mid_now} (replaced {', '.join(mid_old)})", "; "),
        ("judges " + " + ".join(f"{j} ({c} cells)" for j, c in judges), ". "),
        ("Mixed identity → descriptive only, NOT a pooled leaderboard", ""),
    ], max_lines=2)
    return fig


# =============================================================================
# Driver
# =============================================================================
FIGURES = (
    ("routerbench", "routerbench_quality_cost_refined", "routerbench", load_routerbench, figure_routerbench),
    ("systembench", "systembench_composition_refined", "systembench", load_systembench, figure_systembench),
    ("semantic", "semantic_protocol_sensitivity_refined", "semantic", load_semantic, figure_semantic),
)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("figures", nargs="*", help="subset: routerbench / systembench / semantic")
    ap.add_argument("--strict", action="store_true", help="non-zero exit if the layout audit finds problems")
    args = ap.parse_args(argv)
    wanted = {w.lower() for w in args.figures}
    unknown = wanted - {f[0] for f in FIGURES}
    if unknown:
        ap.error(f"unknown figure name(s) {sorted(unknown)}")

    root = find_repo_root()
    paths = resolve_inputs(root)
    apply_dark_house_style()
    print(f"[render_figures_a] repo root {root}")
    print(f"[render_figures_a] python {sys.version.split()[0]} · matplotlib {mpl.__version__} · "
          f"fonts {' / '.join(FONT_STACK)} · png {PNG_DPI} dpi")
    print(f"[render_figures_a] frozen inputs: SHA-256 "
          f"{'verified against the showcase manifest' if VERIFY_PINNED_HASHES else 'NOT verified'}")
    problems = 0
    for alias, stem, _, load, draw in FIGURES:
        if wanted and alias not in wanted:
            continue
        data = load(paths)
        fig = draw(data)
        problems += len(audit_layout(fig, stem))
        for path in export(fig, stem):
            print(f"[render_figures_a] wrote {path} ({path.stat().st_size:,} bytes, "
                  f"sha256 {sha256_of(path)[:16]}…)")
        plt.close(fig)
    print(f"[render_figures_a] done — layout problems: {problems}")
    return 1 if (args.strict and problems) else 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""reproduce_original.py — 逐字节复现三张冻结图，验证「原始生成方式」已被准确找回。

代码逐字取自 2026-10-09 ~ 10-12 的会话记录（当时为内联执行、未入库）：
  图1 routerbench_quality_cost.png       —— 2026-10-11 P0-2 勘误后的终版代码
  图2 systembench_composition.png        —— 2026-10-12 标签/数值直标修复后的终版代码
  图3 semantic_protocol_sensitivity.png  —— 2026-10-09 ast.literal_eval 修复后的终版代码

三张图的 SHA-256 记录在 benchmarks/showcase/manifests/showcase_manifest.json（CI 校验）。
本脚本把图渲染到临时目录（绝不覆盖冻结层），再与 manifest hash 逐张比对。

用法（仓库根目录，需 matplotlib）：
  python benchmarks/showcase/figures/candidates/A/reproduce_original.py [输出目录]
默认输出 /tmp/lloom-repro/。退出码 0 = 三张全部逐字节一致。
"""
from __future__ import annotations

import ast
import csv
import hashlib
import json
import sys
from pathlib import Path

import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt

HERE = Path(__file__).resolve().parent
SHOWCASE = HERE.parents[2]                 # candidates/A → candidates → figures → showcase
FD = SHOWCASE / 'figure_data'
MANIFEST = SHOWCASE / 'manifests' / 'showcase_manifest.json'
OUT = Path(sys.argv[1]) if len(sys.argv) > 1 else Path('/tmp/lloom-repro')
OUT.mkdir(parents=True, exist_ok=True)

# 原始样式令牌（三张图共用，逐字保留）
ORIGINAL_STYLE = {'figure.facecolor': '#1a1a2e', 'axes.facecolor': '#16213e',
                  'axes.edgecolor': '#e0e0e0', 'axes.labelcolor': '#e0e0e0',
                  'text.color': '#e0e0e0', 'xtick.color': '#c0c0c0',
                  'ytick.color': '#c0c0c0', 'font.size': 10,
                  'axes.titlesize': 11, 'figure.dpi': 150}


def fig_routerbench() -> Path:
    rows = list(csv.DictReader((FD / 'routerbench_v02_frontier.csv').open()))
    fig, ax = plt.subplots(figsize=(8.5, 5.5))
    colors = {'Always Strong': '#e94560', 'Best Single': '#f5c518',
              'LLooM P2 Frozen (softgate0)': '#4ecca3', 'Cost-matched Random': '#8d99ae',
              'Strong-share-matched Random': '#a471c9',
              'Oracle (hindsight, not deployable)': '#555f6e'}
    offsets = {'Always Strong': (10, -14), 'Best Single': (8, 8),
               'LLooM P2 Frozen (softgate0)': (-10, 10), 'Cost-matched Random': (8, -14),
               'Strong-share-matched Random': (8, -16),
               'Oracle (hindsight, not deployable)': (8, 6)}
    for r in rows:
        q, c = float(r['quality_mean']), float(r['cost_mean_per_query_usd']) * 1000
        ax.scatter(c, q, s=140, c=colors[r['strategy']], zorder=3,
                   edgecolors='white', linewidths=0.8)
        dx, dy = offsets[r['strategy']]
        ax.annotate(r['strategy'], (c, q), textcoords='offset points', xytext=(dx, dy),
                    fontsize=8.5, color='#f0f0f0')
    ax.set_xlabel('Cost per query (×$10⁻³)')
    ax.set_ylabel('Quality (mean)')
    ax.set_title('RouterBench v0.2 frozen test (n=12,345): quality–cost trade-offs\n'
                 'P2 Frozen (lloom@softgate0) · Best Single dominates on point estimates '
                 '— shown, not hidden')
    ax.grid(alpha=0.25)
    bs = next(r for r in rows if r['key'] == 'best_single')
    p2 = next(r for r in rows if r['key'] == 'lloom')
    ax.annotate('', xy=(float(bs['cost_mean_per_query_usd']) * 1000, float(bs['quality_mean'])),
                xytext=(float(p2['cost_mean_per_query_usd']) * 1000, float(p2['quality_mean'])),
                arrowprops=dict(arrowstyle='->', color='#f5c518', ls='--', alpha=0.7))
    fig.tight_layout()
    out = OUT / 'routerbench_quality_cost.png'
    fig.savefig(out)
    plt.close(fig)
    return out


def fig_systembench() -> Path:
    rows = list(csv.DictReader((FD / 'systembench_v01_composition.csv').open()))
    short = {'B2 Strong+Sequential': 'B2', 'B3 Strong+Parallel': 'B3',
             'B4 P2 Router+Parallel': 'B4', 'O1 Node Oracle (upper bound)': 'O1 Oracle\n(upper bound)'}
    fig, (axA, axB) = plt.subplots(1, 2, figsize=(12, 4.9))
    x = range(len(rows))
    w = 0.38
    c_vals = [float(r['cost_per_workflow_usd']) * 1000 for r in rows]
    q_vals = [float(r['completion_proxy']) * 100 for r in rows]
    axA.bar([i - w / 2 for i in x], c_vals, w, color='#4ecca3')
    axA2 = axA.twinx()
    axA2.bar([i + w / 2 for i in x], q_vals, w, color='#e94560', alpha=0.85)
    for i, (c, q) in enumerate(zip(c_vals, q_vals)):
        axA.annotate(f'{c:.2f}', (i - w / 2, c), textcoords='offset points', xytext=(0, 4),
                     ha='center', fontsize=8, color='#7fe8d0')
        axA2.annotate(f'{q:.1f}%', (i + w / 2, q), textcoords='offset points', xytext=(0, 4),
                      ha='center', fontsize=8, color='#ff8a9e')
    axA.set_xticks(list(x))
    axA.set_xticklabels([short[n] for n in (r['strategy'] for r in rows)], fontsize=9)
    axA.set_ylabel('Cost per workflow (×$10⁻³)')
    axA2.set_ylabel('Completion proxy (%)')
    axA.set_title('A · Fixed workflow + frozen outcomes:\n'
                  'teal = cost/workflow (×$10⁻³) · red = completion proxy (%)', fontsize=10)
    axA.set_ylim(0, 3.4)
    axA2.set_ylim(0, 30)
    mk = {r['strategy']: (float(r['simulated_makespan_ms_mean']),
                          r['simulated_makespan_ms_median'], r['simulated_makespan_ms_p90'])
          for r in rows}
    bars = axB.bar([short[r['strategy']] for r in rows], [mk[r['strategy']][0] for r in rows],
                   color=['#e94560', '#4ecca3', '#4ecca3', '#555f6e'])
    for b, r in zip(bars, rows):
        m_, med, p90 = mk[r['strategy']]
        axB.annotate(f'mean {m_:.0f}\nmed {med} / p90 {p90}',
                     (b.get_x() + b.get_width() / 2, b.get_height()),
                     textcoords='offset points', xytext=(0, 6), ha='center', fontsize=7.5,
                     color='#f0f0f0')
    axB.set_ylabel('Simulated makespan (ms)')
    axB.set_ylim(0, 2650)
    axB.set_title('B · Simulated makespan: mean + median/p90\n'
                  '(duration profile emulation, NOT wall-clock)', fontsize=10)
    fig.suptitle('SystemBench v0.1 · L1 Frozen Composition (80 cases, test 65, 327 nodes)', y=1.00)
    fig.tight_layout()
    out = OUT / 'systembench_composition.png'
    fig.savefig(out, bbox_inches='tight')
    plt.close(fig)
    return out


def fig_semantic() -> Path:
    rows = list(csv.DictReader((FD / 'semantic_protocol_sensitivity.csv').open()))
    fig, (axA, axB) = plt.subplots(1, 2, figsize=(12, 4.8))
    labels = [f"{r['profile']}\n{'L1 matrix' if 'S12.6' in r['source'] else 'probe n=6'}" for r in rows]
    tr = [float(r['truncation_rate']) * 100 for r in rows]
    axA.bar(labels, tr, color=['#e94560', '#f5c518', '#e94560', '#f5c518'])
    axA.set_ylabel('Truncation rate (%)')
    axA.set_title('A · Truncation rate by profile\n(higher budget → less truncation)')
    axA.tick_params(axis='x', labelsize=7.5)
    tiers = ['weak', 'mid', 'strong']
    tcolors = {'weak': '#4ecca3', 'mid': '#f5c518', 'strong': '#e94560'}
    bottoms = [0] * len(rows)
    for t in tiers:
        vals = [ast.literal_eval(r['winner_distribution']).get(t, 0) for r in rows]
        axB.bar(labels, vals, bottom=bottoms, label=t, color=tcolors[t])
        bottoms = [b + v for b, v in zip(bottoms, vals)]
    axB.set_ylabel('winner nodes (scored)')
    axB.set_title('B · Winner distribution by tier\n(exploratory — mixed identity, see audit)')
    axB.legend(fontsize=8)
    axB.tick_params(axis='x', labelsize=7.5)
    fig.suptitle('Semantic protocol sensitivity: output budget changes winners\n'
                 'probe agreement 4/6 (REVIEW) · L1 matrix agreement 16/32 (descriptive)', y=1.04)
    fig.tight_layout()
    out = OUT / 'semantic_protocol_sensitivity.png'
    fig.savefig(out, bbox_inches='tight')
    plt.close(fig)
    return out


def main() -> int:
    plt.rcParams.update(ORIGINAL_STYLE)
    manifest = json.loads(MANIFEST.read_text())
    expected = {Path(f['path']).name: f['sha256'] for f in manifest['figures']}
    results = []
    for name, fn in (('routerbench_quality_cost.png', fig_routerbench),
                     ('systembench_composition.png', fig_systembench),
                     ('semantic_protocol_sensitivity.png', fig_semantic)):
        out = fn()
        got = hashlib.sha256(out.read_bytes()).hexdigest()
        exp = expected[name]
        results.append((name, got == exp, got, exp))
        print(f"{'✓ 逐字节一致' if got == exp else '✗ 不一致'}  {name}  "
              f"{out.stat().st_size:,} bytes  sha256 {got[:16]}…  (manifest {exp[:16]}…)")
    print(f"matplotlib {matplotlib.__version__} · 输出目录 {OUT}")
    return 0 if all(ok for _, ok, _, _ in results) else 1


if __name__ == '__main__':
    sys.exit(main())

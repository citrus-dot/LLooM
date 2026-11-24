#!/usr/bin/env python3
"""render_core.py — 核心三图的精修版（原始样式：同底色、同调色板、同字体）。

与冻结三图的关系：数据与结论完全一致，只改排版与信息密度。修复的旧版缺陷：
  图1  Oracle 单点把纵轴拉宽、五个真实策略挤在角落、标签压边  → 放大主面板 + Oracle 缩略图
  图1  没有不确定度                                            → P2 的 95% CI 十字须 + 森林图面板
  图2  成本/完成率用「指标色」（teal=成本, red=完成率），与图1 的「策略色」冲突 → 统一为策略色
  图2  三根相同的 500ms 柱、无分位数                            → median / mean / p90 三层标记
  图3  红/黄既表示预算档又表示模型层级                          → 预算用明度编码、层级用策略色
冻结层不触碰。用法（仓库根目录，需 matplotlib）：
  python benchmarks/showcase/figures/candidates/A/render_core.py [routerbench systembench semantic]
"""
from __future__ import annotations

import ast
import json
import sys
from pathlib import Path

import matplotlib.pyplot as plt

from lloom_style import (BENCH, GRAY, NOTE, PANEL, PURPLE, RED, SLATE, TEAL, TICK,
                         BG, YELLOW, csvrows, frame, J, panel, save, use)

OUT = Path(__file__).resolve().parent / 'core'
TIER = {'weak': TEAL, 'mid': YELLOW, 'strong': RED}
TIERS = ('weak', 'mid', 'strong')
PROFILES = ('P1536', 'P4096')
C_TIGHT, C_WIDE = SLATE, TICK            # 预算档用明度编码（紧预算 = 暗，宽预算 = 亮）


def l1_agreement() -> tuple[int, int]:
    """从 L1 jsonl 现算双预算 winner 一致率（规则同 Pool Audit：argmax 分数，平手取低成本）。"""
    cells = [json.loads(l) for l in (BENCH / 'systembench/matrices/semantic_outcomes_l1.jsonl')
             .read_text(encoding='utf-8').split('\n') if l.strip()]
    by: dict = {}
    for c in cells:
        by.setdefault((c['system_case_id'], c['node_id'], c['generation_profile']), {})[c['tier']] = c
    win = {}
    for key, d in by.items():
        if len(d) == 3 and all(d[t]['judge_score'] is not None for t in TIERS):
            win[key] = sorted(TIERS, key=lambda t: (-d[t]['judge_score'], d[t]['cost_usd']))[0]
    pairs = [(k[0], k[1]) for k in win if k[2] == PROFILES[0] and (k[0], k[1], PROFILES[1]) in win]
    agree = sum(win[(c, n, PROFILES[0])] == win[(c, n, PROFILES[1])] for c, n in pairs)
    return agree, len(pairs)


# ═══════════════════════════ 图 1 ═══════════════════════════
def core_routerbench() -> None:
    fr = {r['key']: r for r in csvrows('routerbench_v02_frontier.csv')}
    ci = J(BENCH / 'routerbench/reports/v02_test_report.json')['bootstrap_ci']
    Q = {k: float(v['quality_mean']) for k, v in fr.items()}
    C = {k: float(v['cost_mean_per_query_usd']) * 1000 for k, v in fr.items()}
    n = int(fr['lloom']['n'])

    fig = plt.figure(figsize=(13, 6.0))
    gs = fig.add_gridspec(1, 2, width_ratios=[1.75, 1.0], wspace=0.14)
    frame(fig, f'RouterBench v0.2 — quality–cost trade-offs on the frozen test set (n = {n:,})',
          'P2 Frozen (run lloom@softgate0) saves cost vs Always Strong and beats both matched-random controls; '
          'it does NOT beat Best Single on point estimates',
          'Sources: benchmarks/showcase/figure_data/routerbench_v02_frontier.csv · '
          'benchmarks/routerbench/reports/v02_test_report.json (runs, bootstrap_ci)\n'
          'Frozen test split · pool R7 (deephermes / r1-distill / intern-s1-mini) · policy P2_softgate0 · '
          'instance-level paired bootstrap, B = 10,000, seed 3407 · cost = source-reported USD per query',
          top=0.80, bottom=0.19)

    # ── A · 放大的质量–成本平面 ──
    ax = fig.add_subplot(gs[0, 0])
    ax.set_xlim(0.64, 0.97)
    ax.set_ylim(0.554, 0.614)
    for k, col in (('cost_matched_random', GRAY), ('strong_share_matched_random', PURPLE)):
        ax.scatter(C[k], Q[k], s=110, facecolors='none', edgecolors=col, linewidths=1.8, zorder=4)
    for k, col in (('always_strong', RED), ('best_single', YELLOW), ('lloom', TEAL)):
        ax.scatter(C[k], Q[k], s=170, color=col, edgecolors='white', linewidths=0.9, zorder=5)
    ax.scatter(C['lloom'], Q['lloom'], s=430, facecolors='none', edgecolors=TEAL,
               linewidths=1.5, alpha=0.6, zorder=5)
    # P2 相对 Always Strong 的 95% CI 十字须（由 bootstrap_ci 现算）
    s, r = ci['saving_vs_strong'], ci['retention_vs_strong']
    px, py = C['lloom'], Q['lloom']
    xlo, xhi = (C['always_strong'] * (1 - s['ci95_high']), C['always_strong'] * (1 - s['ci95_low']))
    ylo, yhi = (Q['always_strong'] * r['ci95_low'], Q['always_strong'] * r['ci95_high'])
    ax.plot([xlo, xhi], [py, py], color=NOTE, lw=1.5, zorder=6,
            label='95% CI vs Always Strong (paired bootstrap)')
    ax.plot([px, px], [ylo, yhi], color=NOTE, lw=1.5, zorder=6)
    for xc in (xlo, xhi):
        ax.plot([xc, xc], [py - 0.0007, py + 0.0007], color=NOTE, lw=1.5, zorder=6)
    for yc in (ylo, yhi):
        ax.plot([px - 0.0022, px + 0.0022], [yc, yc], color=NOTE, lw=1.5, zorder=6)
    # 直接标注
    bold = dict(textcoords='offset points', fontsize=10.5, fontweight='bold')
    plain = dict(textcoords='offset points', fontsize=9.5)
    ax.annotate('Best Single', (C['best_single'], Q['best_single']), xytext=(0, 13),
                ha='center', color=YELLOW, **bold)
    ax.annotate('LLooM P2 Frozen', (px, py), xytext=(-15, -17), ha='right', color=TEAL, **bold)
    ax.annotate('Always Strong', (C['always_strong'], Q['always_strong']), xytext=(-12, 12),
                ha='right', color=RED, **bold)
    ax.annotate('Cost-matched Random', (C['cost_matched_random'], Q['cost_matched_random']),
                xytext=(12, -4), ha='left', color=GRAY, **plain)
    ax.annotate('Strong-share-matched Random', (C['strong_share_matched_random'], Q['strong_share_matched_random']),
                xytext=(0, -16), ha='center', color=PURPLE, **plain)
    # 支配箭头：Best Single → P2
    ax.annotate('', xy=(px - 0.007, py + 0.0014), xytext=(C['best_single'] + 0.007, Q['best_single'] - 0.0014),
                arrowprops=dict(arrowstyle='->', color=YELLOW, ls='--', lw=1.7, alpha=0.9))
    ax.text(0.775, 0.6042,
            'Best Single dominates P2 on point estimates\n(higher quality, lower cost)',
            ha='center', va='bottom', fontsize=9.5, color=YELLOW)
    # Oracle 缩略图（保留全局视野，不挤压主轴）
    axin = ax.inset_axes([0.055, 0.07, 0.31, 0.31])
    for k, col in (('always_strong', RED), ('best_single', YELLOW), ('lloom', TEAL), ('oracle', SLATE)):
        axin.scatter(C[k], Q[k], s=26, color=col, edgecolors='white', linewidths=0.5, zorder=4)
    axin.add_patch(plt.Rectangle((0.64, 0.554), 0.33, 0.06, fill=False, ec=NOTE, ls='--', lw=0.8))
    axin.text(C['oracle'] + 0.06, Q['oracle'] - 0.008, 'Oracle (not deployable)',
              fontsize=7.5, color=TICK, va='center')
    axin.set_xlim(0, 1.02)
    axin.set_ylim(0.545, 0.735)
    axin.set_facecolor(BG)
    axin.set_yticks([])
    axin.tick_params(labelsize=7)
    axin.set_title('Global view (Oracle is off the main scale)', fontsize=8, color=TICK, pad=3)
    ax.set_xlabel('Cost per query (×$10⁻³)')
    ax.set_ylabel('Quality (mean)')
    ax.legend(loc='upper right', fontsize=9.5, labelcolor=NOTE)
    panel(ax, 'A · Five deployable strategies (zoomed)')

    # ── B · 冻结 bootstrap 区间（四行，各自独立刻度）──
    bx = fig.add_subplot(gs[0, 1])
    bx.axis('off')
    bx.set_title('B · Frozen bootstrap 95% CIs (B = 10,000)', loc='left', fontsize=12,
                 color=NOTE, pad=10)
    d1, d2 = ci['quality_delta_vs_cost_matched'], ci['quality_delta_vs_strong_share_matched']
    rows = [('Cost saving vs Always Strong (%)', s['point'] * 100, s['ci95_low'] * 100,
             s['ci95_high'] * 100, 0.0, 'CI excludes 0', 2),
            ('Quality retention vs Always Strong', r['point'], r['ci95_low'],
             r['ci95_high'], 1.0, 'CI includes 1.0', 4),
            ('ΔQuality vs cost-matched random (pp)', d1['point'] * 100, d1['ci95_low'] * 100,
             d1['ci95_high'] * 100, 0.0, 'CI excludes 0', 2),
            ('ΔQuality vs share-matched random (pp)', d2['point'] * 100, d2['ci95_low'] * 100,
             d2['ci95_high'] * 100, 0.0, 'CI excludes 0', 2)]
    for i, (name, pt, lo, hi, ref, note, nd) in enumerate(rows):
        y_top = 0.92 - i * 0.235          # 每行预算：名称 .05 + 数值 .04 + 区间 .10 + 行距 .045
        bx.text(0.0, y_top, name, fontsize=9.5, color=NOTE, va='top')
        bx.text(0.0, y_top - 0.064, f'{pt:.{nd}f}   [{lo:.{nd}f}, {hi:.{nd}f}]', fontsize=9.5,
                color=TEAL, va='top', fontweight='bold')
        bx.text(1.0, y_top - 0.064, note, fontsize=8.5, color=TICK, va='top', ha='right')
        a = bx.inset_axes([0.0, y_top - 0.212, 1.0, 0.10])
        span = hi - lo
        pad = 0.6 if ref > 0 else 0.9
        a.set_xlim(ref - pad * span, hi + 0.25 * span)
        a.axvline(ref, color=GRAY, ls='--', lw=1.1, zorder=2)
        a.hlines(0, lo, hi, color=TEAL, lw=3.2, zorder=3)
        a.vlines([lo, hi], -0.45, 0.45, color=TEAL, lw=1.6, zorder=3)
        a.plot([pt], [0], 'o', color=NOTE, ms=6, zorder=4)
        a.set_yticks([])
        a.set_xticks([])
        a.grid(False)
    bx.text(0.0, 0.985, 'dashed line = no-effect reference (0, or 1.0 for the ratio)',            fontsize=8.5, color=TICK, va='bottom', transform=bx.transAxes)
    save(fig, OUT / '01_routerbench_quality_cost')


# ═══════════════════════════ 图 2 ═══════════════════════════
def core_systembench() -> None:
    rows = {r['key']: r for r in csvrows('systembench_v01_composition.csv')}
    v = J(BENCH / 'systembench/reports/v01_report.json')
    ci = v['bootstrap_ci']['routing_d_cost']
    gain = v['routing_gain_b4_vs_b3']['d_cost_pct']          # 报告主值（点估计）
    cases = [json.loads(l) for l in (BENCH / 'systembench/cases/system_cases.jsonl')
             .read_text(encoding='utf-8').split('\n') if l.strip()]
    n_nodes = sum(len(c['nodes']) for c in cases)

    def f(k, col):
        return float(rows[k][col])

    fig, (ax, bx) = plt.subplots(1, 2, figsize=(13, 5.8),
                                 gridspec_kw={'width_ratios': [1.3, 1.0], 'wspace': 0.3})
    frame(fig, 'SystemBench v0.1 — routing and scheduling effects in frozen workflow composition',
          f"{v['n_cases']} cases (test {v['n_test']}) · {n_nodes} nodes · routing cuts cost with completion "
          'unchanged; parallel scheduling cuts simulated makespan',
          'Sources: benchmarks/showcase/figure_data/systembench_v01_composition.csv · '
          'benchmarks/systembench/reports/v01_report.json (summary, routing_gain_b4_vs_b3, bootstrap_ci)\n'
          'L1 frozen outcome replay (no new inference) · makespan = completion_tokens × 2 ms simulated, '
          'NOT wall-clock · workflow-group paired bootstrap, unit = system_case, B = 10k, seed 3407',
          left=0.17, bottom=0.2)
    order = [('B2_workflow_strong_seq', 'B2  Strong + Sequential', RED, False),
             ('B3_workflow_strong_par', 'B3  Strong + Parallel', RED, False),
             ('B4_workflow_p2_par', 'B4  LLooM P2 + Parallel', TEAL, False),
             ('O1_node_oracle_par', 'O1  Node Oracle', SLATE, True)]
    ys = [3, 2, 1, 0]
    names = [name for _, name, _, _ in order]
    # ── A · 路由效果：成本横条 ──
    for y, (k, name, col, hollow) in zip(ys, order):
        cost = f(k, 'cost_per_workflow_usd') * 1000
        if hollow:
            ax.barh(y, cost, height=0.5, color='none', edgecolor=SLATE, hatch='////', linewidth=1.2)
            ax.text(cost + 0.08, y, f'{cost:.2f}  (hindsight upper bound)',
                    va='center', fontsize=9.5, color=TICK)
        else:
            ax.barh(y, cost, height=0.5, color=col)
            ax.text(0.07, y, f'{cost:.2f}', va='center', ha='left', fontsize=10.5,
                    color=BG, fontweight='bold')
    b3c = f('B3_workflow_strong_par', 'cost_per_workflow_usd') * 1000
    lo, hi = b3c * (1 + ci['ci95_low']), b3c * (1 + ci['ci95_high'])
    ax.plot([lo, hi], [1, 1], color=NOTE, lw=1.8, zorder=5)
    for x in (lo, hi):
        ax.plot([x, x], [0.84, 1.16], color=NOTE, lw=1.8, zorder=5)
    ax.text(lo, 0.62, f'95% CI of the change vs B3:  [{ci["ci95_low"] * 100:.2f}%, {ci["ci95_high"] * 100:.2f}%]',
            fontsize=9.5, color=NOTE, va='center')
    # 完成率 / Q_node 文字列（B2–B4 数值相同，不画重复柱）
    ax.axvline(3.45, color=SLATE, lw=1)
    ax.text(3.78, 3.62, 'completion\nproxy', fontsize=9.5, color=TICK, va='center', ha='center')
    ax.text(5.12, 3.62, 'Q_node\n(mean)', fontsize=9.5, color=TICK, va='center', ha='center')
    for y, (k, *_rest) in zip(ys, order):
        ax.text(3.78, y, f"{f(k, 'completion_proxy') * 100:.1f}%", fontsize=10.5, color=NOTE,
                va='center', ha='center')
        ax.text(5.12, y, f"{f(k, 'q_node_mean'):.4f}", fontsize=10.5, color=NOTE, va='center',
                ha='center')
    ax.text(4.45, -0.52, 'same for B2 / B3 / B4: routing changes cost, not quality',
            fontsize=9, color=YELLOW, ha='center', va='center')
    ax.set_yticks(ys)
    ax.set_yticklabels(names, fontsize=10.5)
    ax.set_xlim(0, 6.6)
    ax.set_ylim(-0.75, 3.85)
    ax.set_xlabel('Cost per workflow (×$10⁻³)')
    ax.grid(axis='y', visible=False)
    panel(ax, f'A · Routing effect (B3 → B4): cost {gain:.2f}%')
    # ── B · 调度效果：median / mean / p90 ──
    for y, (k, name, col, hollow) in zip(ys, order):
        med, mean, p90 = (f(k, 'simulated_makespan_ms_median'), f(k, 'simulated_makespan_ms_mean'),
                          f(k, 'simulated_makespan_ms_p90'))
        colr = SLATE if hollow else col
        bx.hlines(y, med, p90, color=colr, lw=5, zorder=3)
        bx.plot([med], [y], 'o', color=(PANEL if hollow else colr), mec=colr, ms=10, mew=2, zorder=4)
        bx.plot([mean], [y], marker='|', color=NOTE, ms=15, mew=2, zorder=5)
        if p90 - med > 1:
            bx.text((med + p90) / 2, y + 0.30, f'median {med:,.0f} · mean {mean:,.0f} · p90 {p90:,.0f}',
                    ha='center', fontsize=9.5, color=NOTE)
        else:
            bx.text(med + 140, y, f'{med:,.0f} ms (median = mean = p90)', va='center',
                    fontsize=9.5, color=TICK)
    bx.set_yticks(ys)
    bx.set_yticklabels(names, fontsize=10.5)
    bx.set_xlim(0, 4600)
    bx.set_ylim(-0.75, 3.85)
    bx.set_xlabel('Simulated makespan (ms)', fontsize=10.5)
    bx.grid(axis='y', visible=False)
    bx.text(0.02, 0.02, '● median    | mean    ━ whisker out to p90\n'
                        'simulated duration profile — NOT wall-clock',
            transform=bx.transAxes, fontsize=9, color=TICK, va='bottom')
    panel(bx, 'B · Scheduling effect (B2 → B3)')
    save(fig, OUT / '02_systembench_composition')


# ═══════════════════════════ 图 3 ═══════════════════════════
def core_semantic() -> None:
    src = csvrows('semantic_protocol_sensitivity.csv')
    ps = J(BENCH / 'systembench/reports/s12_5_protocol_stability.json')
    tm = ps['tier_means']
    probe_agree = round(ps['winner_agreement'] * 6)
    agree, pairs = l1_agreement()
    by = {(('l1' if 'S12.6' in r['source'] else 'probe'), r['profile']): r for r in src}
    order = [('probe', 'P1536'), ('probe', 'P4096'), ('l1', 'P1536'), ('l1', 'P4096')]
    pos = [0.0, 0.8, 2.2, 3.0]
    fig, (a, b, c) = plt.subplots(1, 3, figsize=(13, 5.8),
                                  gridspec_kw={'width_ratios': [1.0, 1.12, 1.12], 'wspace': 0.26})
    frame(fig, 'Semantic protocol sensitivity — output budget changes who wins',
          f'controlled probe: winner agreement {probe_agree}/6  ·  L1 matrix: {agree}/{pairs} (descriptive)  '
          '·  mixed model / judge identity → diagnostic only, NOT a pooled leaderboard',
          'Sources: benchmarks/showcase/figure_data/semantic_protocol_sensitivity.csv · '
          'benchmarks/systembench/reports/s12_5_protocol_stability.json · '
          'benchmarks/systembench/matrices/semantic_outcomes_l1.jsonl\n'
          'P1536 / P4096 = max_output_tokens. Probe: 6 nodes, qwen3.6 pool only, judge qwen-turbo. '
          'L1 matrix: 33 independent nodes × 3 models × 2 profiles = 198 cells, 197 scored, 178 truncated; '
          'mid tier = qwen3.7-plus (replaced qwen3.6-plus); judges qwen3.8-flash (114 cells) + qwen3.7-max (84 cells)',
          top=0.815, bottom=0.245)
    # ── A · 斜率图 ──
    for t in TIERS:
        y0, y1 = tm['P1536'][t], tm['P4096'][t]
        a.plot([0, 1], [y0, y1], color=TIER[t], lw=2.4, marker='o', ms=8, mec=PANEL, mew=1.2, zorder=4)
        a.text(-0.08, y0, f'{t} {y0:.3f}', ha='right', va='center', color=TIER[t], fontsize=10)
        a.text(1.08, y1, f'{y1:.3f} {t}', ha='left', va='center', color=TIER[t], fontsize=10)
    a.set_xlim(-0.72, 1.72)
    a.set_ylim(0.80, 1.00)
    a.set_xticks([0, 1])
    a.set_xticklabels(['P1536\n1,536 tokens', 'P4096\n4,096 tokens'])
    a.set_yticks([])
    a.grid(False)
    a.set_ylabel('Mean judge score\n(controlled probe)')
    a.text(0.5, 0.806, 'weak: 1st → 3rd', ha='center', fontsize=9.5, color=NOTE)
    panel(a, 'A · Probe: tier mean score')
    # ── B · 截断率 / C · winner 分布 ──
    for (kind, pr), x in zip(order, pos):
        r = by[(kind, pr)]
        rate = float(r['truncation_rate']) * 100
        b.bar(x, rate, width=0.62, color=(C_TIGHT if pr == 'P1536' else C_WIDE), zorder=3)
        b.text(x, rate + 2.0, f'{rate:.1f}%', ha='center', va='bottom', fontsize=10.5,
               color=NOTE, fontweight='bold')
        b.text(x, rate + 11.5, f"{r['truncated']} / {r['n_cells']} cells", ha='center',
               va='bottom', fontsize=8.5, color=TICK)
        winners = ast.literal_eval(r['winner_distribution'])
        base = 0.0
        for t in TIERS:
            cnt = winners.get(t, 0)
            if cnt:
                c.bar(x, cnt, width=0.62, bottom=base, color=TIER[t], zorder=3)
                if cnt >= 3:
                    c.text(x, base + cnt / 2, str(cnt), ha='center', va='center', fontsize=9.5,
                           color=BG, fontweight='bold', zorder=4)
                base += cnt
    for axx in (b, c):
        axx.set_xticks(pos)
        axx.set_xticklabels([pr for _, pr in order], fontsize=10)
        axx.tick_params(axis='x', length=0)
        axx.grid(axis='x', visible=False)
        axx.text(0.4, -0.135, 'probe · 6 nodes', transform=axx.get_xaxis_transform(),
                 ha='center', fontsize=10, color=NOTE)
        axx.text(2.6, -0.135, 'L1 matrix · 33 nodes', transform=axx.get_xaxis_transform(),
                 ha='center', fontsize=10, color=NOTE)
        axx.set_xlim(-0.6, 3.6)
    b.set_ylim(0, 128)
    b.set_ylabel('Truncated cells (%)')
    b.legend(handles=[plt.Rectangle((0, 0), 1, 1, color=C_TIGHT, ec=TICK, lw=0.8),
                      plt.Rectangle((0, 0), 1, 1, color=C_WIDE)],
             labels=['P1536 (tight)', 'P4096 (wide)'], loc='upper right', fontsize=8.5,
             labelcolor=NOTE, handlelength=1.3)
    panel(b, 'B · Truncation rate')
    c.set_ylim(0, 47)
    c.set_ylabel('Winner nodes (scored)')
    for x0, x1, txt, yb in ((0.0, 0.8, f'agreement {probe_agree}/6', 10.5),
                            (2.2, 3.0, f'agreement {agree}/{pairs}', 37.5)):
        c.plot([x0, x0, x1, x1], [yb - 2, yb, yb, yb - 2], color=TICK, lw=1.1)
        c.text((x0 + x1) / 2, yb + 1.0, txt, ha='center', va='bottom', fontsize=9.5, color=NOTE)
    c.legend(handles=[plt.Rectangle((0, 0), 1, 1, color=TIER[t]) for t in TIERS], labels=list(TIERS),
             loc='upper left', fontsize=9.5, labelcolor=NOTE)
    panel(c, 'C · Winner by tier')
    fig.text(0.988, 0.975, 'EXPLORATORY', ha='right', va='top', fontsize=10, color=YELLOW,
             fontweight='bold', bbox=dict(boxstyle='round,pad=0.42', fc=BG, ec=YELLOW))
    save(fig, OUT / '03_semantic_protocol_sensitivity')


if __name__ == '__main__':
    use()
    want = set(sys.argv[1:])
    todo = [('routerbench', core_routerbench), ('systembench', core_systembench),
            ('semantic', core_semantic)]
    for name, fn in todo:
        if not want or name in want:
            fn()

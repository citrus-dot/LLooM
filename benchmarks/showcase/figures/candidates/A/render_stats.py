#!/usr/bin/env python3
"""render_stats.py — PPT 用统计图（6 张，中文标注，沿用原始三图的样式令牌）。

每张图只回答一个问题、标题即结论；所有数字从冻结文件现算，脚本不含手填数值。
冻结层不触碰。用法（仓库根目录，需 matplotlib）：
  python benchmarks/showcase/figures/candidates/A/render_stats.py [s1 s2 s3 s4 s5 s6]
"""
from __future__ import annotations

import json
import re
import sys
from collections import Counter, defaultdict
from pathlib import Path

import matplotlib.pyplot as plt
from matplotlib.colors import LinearSegmentedColormap
from matplotlib.patches import Patch, Rectangle

from lloom_style import (BENCH, BG, GRAY, NOTE, PANEL, PURPLE, RED, SLATE, TEAL, TICK,
                         YELLOW, frame, J, panel, save, use)

OUT = Path(__file__).resolve().parent / 'stats'
WEAK_M, MID_M, STR_M = ('deephermes_3_llama_3_8b_preview', 'deepseek_r1_distill_qwen_7b',
                        'intern_s1_mini')
V02 = BENCH / 'routerbench/reports/v02_test_report.json'


def forest_row(bx, y_top, name, pt, lo, hi, ref=0.0, nd=2, note=None):
    """一行区间图：名称 / 数值 / 迷你轴（参考线 + 区间 + 点）。纵向预算同核心图 1 面板 B。"""
    bx.text(0.0, y_top, name, fontsize=10.5, color=NOTE, va='top')
    bx.text(0.0, y_top - 0.064, f'+{pt:.{nd}f}   [{lo:.{nd}f}, {hi:.{nd}f}]' if pt > 0
            else f'{pt:.{nd}f}   [{lo:.{nd}f}, {hi:.{nd}f}]',
            fontsize=10.5, color=TEAL, va='top', fontweight='bold')
    if note:
        bx.text(1.0, y_top - 0.064, note, fontsize=9, color=TICK, va='top', ha='right')
    a = bx.inset_axes([0.0, y_top - 0.212, 1.0, 0.10])
    span = hi - lo
    a.set_xlim(min(ref, lo) - 0.35 * span, hi + 0.15 * span)
    a.axvline(ref, color=GRAY, ls='--', lw=1.1, zorder=2)
    a.hlines(0, lo, hi, color=TEAL, lw=3.2, zorder=3)
    a.vlines([lo, hi], -0.45, 0.45, color=TEAL, lw=1.6, zorder=3)
    a.plot([pt], [0], 'o', color=NOTE, ms=6, zorder=4)
    a.set_yticks([])
    a.set_xticks([])
    a.grid(False)


# ═══════════════════ s1 · 路由器实际怎么选模 ═══════════════════
def s1_router_selection() -> None:
    rep = J(V02)
    runs = rep['runs']
    sel = runs['lloom@softgate0']['selection_dist']
    n = sum(sel.values())
    weak_pct = 100 * sel[WEAK_M] / n
    saving = rep['bootstrap_ci']['saving_vs_strong']['point'] * 100
    orc_weak = 100 * runs['oracle']['selection_dist'][WEAK_M] / n
    order = [('oracle', 'Oracle（事后上界）'), ('strong_share_matched_random', '强模型占比匹配随机'),
             ('cost_matched_random', '成本匹配随机'), ('best_single', 'Best Single'),
             ('always_strong', 'Always Strong'), ('lloom@softgate0', 'LLooM P2 Frozen')]
    fig, ax = plt.subplots(figsize=(12.6, 6.1))
    frame(fig, f'LLooM P2 只把 {weak_pct:.1f}% 的题交给弱模型，就省下 {saving:.2f}% 成本',
          f'RouterBench v0.2 冻结测试集（n = {n:,}）· 每根条 = 一种策略对全部题目的模型分配 · '
          '右侧为该策略的质量与单题成本',
          '来源：benchmarks/routerbench/reports/v02_test_report.json（runs.*.selection_dist / quality_mean / cost_mean）。\n'
          '弱模型 = deephermes-3-llama-3-8b、中模型 = deepseek-r1-distill-qwen-7b、强模型 = intern-s1-mini（R7 池）。'
          'Best Single = 逐数据集在 calibration 上选出的最优单模型；Oracle = 事后知道每题结果的上界，不可部署。',
          left=0.175, right=0.795, top=0.80, bottom=0.225)
    for y, (k, name) in enumerate(order):
        d = runs[k]['selection_dist']
        tot = sum(d.values())
        shares = [100 * d.get(m, 0) / tot for m in (WEAK_M, MID_M, STR_M)]
        ht = None
        left = 0.0
        for share, col in zip(shares, (TEAL, YELLOW, RED)):
            if share > 0:
                ax.barh(y, share, left=left, height=0.58, color=col, hatch=ht,
                        edgecolor=BG, linewidth=0)
            left += share
        x0 = 0.0
        for share, min_share in zip(shares, (6, 6, 0)):
            if share >= min_share:
                ax.text(x0 + share / 2, y, f'{share:.1f}%', ha='center', va='center',
                        fontsize=10.5, color=BG, fontweight='bold')
            x0 += share
        for xf, txt in ((1.03, f"{runs[k]['quality_mean']:.4f}"),
                        (1.165, f"{runs[k]['cost_mean']:.6f}")):
            ax.text(xf, y, txt, transform=ax.get_yaxis_transform(), va='center',
                    fontsize=10.5, color=NOTE)
    for xf, head in ((1.03, '质量 Q'), (1.165, '单题成本（美元）')):
        ax.text(xf, 5.58, head, transform=ax.get_yaxis_transform(), va='bottom',
                fontsize=9.5, color=TICK)
    ax.add_patch(Rectangle((0, 5 - 0.37), 100, 0.74, fill=False, ec=NOTE, lw=1.2, ls='--'))
    ax.add_patch(Rectangle((0, -0.37), 100, 0.74, fill=False, ec=TICK, lw=1.3, ls=':'))
    ax.annotate(f'事后最优分配中 {orc_weak:.1f}% 的题弱模型就能答对\n—— 这是路由器尚可争取的理论空间',
                xy=(orc_weak / 2, -0.30), xytext=(50, -0.80), fontsize=10.5, color=YELLOW,
                ha='left', va='center',
                arrowprops=dict(arrowstyle='->', color=YELLOW, lw=1.5))
    names = [name for _, name in order]
    ax.set_yticks(range(len(order)))
    ax.set_yticklabels(names, fontsize=11)
    for lbl in ax.get_yticklabels():
        if 'P2' in lbl.get_text():
            lbl.set_fontweight('bold')
            lbl.set_color(TEAL)
    ax.set_xlim(0, 100)
    ax.set_ylim(-1.1, 5.75)
    ax.set_xticks(range(0, 101, 20))
    ax.set_xticklabels([f'{x}%' for x in range(0, 101, 20)])
    ax.set_xlabel(f'占 {n:,} 道题的比例')
    ax.grid(axis='y', visible=False)
    ax.legend(handles=[Patch(color=TEAL, label='弱模型 deephermes-3-8B'),
                       Patch(color=YELLOW, label='中模型 r1-distill-7B'),
                       Patch(color=RED, label='强模型 intern-s1-mini')],
              loc='lower left', bbox_to_anchor=(0, 1.0), ncol=3, fontsize=10.5, labelcolor=NOTE)
    save(fig, OUT / 's1_router_selection')


# ═══════════════════ s2 · 路由 vs 匹配随机对照 ═══════════════════
def s2_router_vs_random() -> None:
    rep = J(V02)
    runs, ci = rep['runs'], rep['bootstrap_ci']
    p2, cmr, ssm = runs['lloom@softgate0'], runs['cost_matched_random'], runs['strong_share_matched_random']
    d1, d2 = ci['quality_delta_vs_cost_matched'], ci['quality_delta_vs_strong_share_matched']
    fig, (a, bx) = plt.subplots(1, 2, figsize=(12.6, 5.9),
                                gridspec_kw={'width_ratios': [1.25, 1.0], 'wspace': 0.2})
    frame(fig, f'同样的花费下，路由比随机分派多答对 {d1["point"] * 100:.2f} 个百分点',
          f"RouterBench v0.2 冻结测试集（n = {int(p2['n']):,}）· 成本匹配随机的单题成本 "
          f"{cmr['cost_mean']:.6f} 美元 ≈ P2 的 {p2['cost_mean']:.6f} 美元；占比匹配随机的强模型调用比例与 P2 相同",
          '来源：benchmarks/routerbench/reports/v02_test_report.json（runs.*.quality_mean / cost_mean，bootstrap_ci.'
          'quality_delta_vs_*）。\n'
          '两种匹配随机对照各跑一次冻结回放：成本匹配 = 期望成本对齐 P2；强模型占比匹配 = 强模型调用比例对齐 P2。'
          '差值的 95% CI 为实例级 paired bootstrap（B = 10,000，seed 3407）。',
          left=0.07, bottom=0.225)
    bars = [('LLooM P2 Frozen', p2, TEAL), ('成本匹配随机', cmr, GRAY), ('强模型占比匹配随机', ssm, PURPLE)]
    for x, (name, run, col) in enumerate(bars):
        a.bar(x, run['quality_mean'] - 0.54, bottom=0.54, width=0.56, color=col, zorder=3)
        a.text(x, run['quality_mean'] + 0.0008, f"{run['quality_mean']:.4f}", ha='center',
               va='bottom', fontsize=11.5, color=NOTE, fontweight='bold')
    for y, col, name in ((runs['always_strong']['quality_mean'], RED, 'Always Strong'),
                         (runs['best_single']['quality_mean'], YELLOW, 'Best Single')):
        a.axhline(y, color=col, ls='--', lw=1.3, zorder=2)
        a.text(2.40, y, f'{name}  {y:.4f}', va='center', ha='left', fontsize=9.5, color=col,
               bbox=dict(fc=PANEL, ec='none', pad=1.6), zorder=5)
    a.set_xticks(range(3))
    a.set_xticklabels([f'{name}\n{run["cost_mean"]:.6f} 美元' for name, run, _ in bars],
                      fontsize=10.5)
    a.tick_params(axis='x', length=0)
    a.set_xlim(-0.55, 3.75)
    a.set_ylim(0.54, 0.615)
    a.set_ylabel('质量 Q（越高越好）')
    a.grid(axis='x', visible=False)
    panel(a, 'A · 质量：柱 = 三种策略（柱下为单题成本，美元/题），虚线 = 两种参照策略')
    bx.axis('off')
    bx.set_title('B · P2 相对随机对照的质量差（百分点）', loc='left', fontsize=12, color=NOTE, pad=10)
    forest_row(bx, 0.80, 'P2 − 成本匹配随机', d1['point'] * 100, d1['ci95_low'] * 100,
               d1['ci95_high'] * 100, note='95% CI 不含 0')
    forest_row(bx, 0.42, 'P2 − 强模型占比匹配随机', d2['point'] * 100, d2['ci95_low'] * 100,
               d2['ci95_high'] * 100, note='95% CI 不含 0')
    bx.text(0.0, 0.985, '虚线 = 0（与随机对照无差别）', fontsize=9, color=TICK, va='bottom',
            transform=bx.transAxes)
    bx.text(0.0, 0.06, '区间整体在 0 右侧 → 路由在做「看内容选模型」，\n而不是按比例随机分派。',
            fontsize=10.5, color=NOTE, va='top', transform=bx.transAxes, linespacing=1.6)
    save(fig, OUT / 's2_router_vs_random')


# ═══════════════════ s3 · 上下文压缩 ═══════════════════
def s3_context_compression() -> None:
    bc = J(BENCH / 'systembench/reports/band_coverage_v02.json')
    v1 = bc['views']['R1_description_only_headline']['semantic_nodes']
    v2 = bc['views']['R2_full_prompt_diagnostic']['semantic_nodes']
    r1, r2 = v1['band_distribution'], v2['band_distribution']
    e1, e2 = v1['multi_model_eligible_rate'] * 100, v2['multi_model_eligible_rate'] * 100
    ratio = bc['routing_context_compression']['ratio']
    fig, (a, b) = plt.subplots(1, 2, figsize=(12.6, 6.0),
                               gridspec_kw={'width_ratios': [1.3, 1.0], 'wspace': 0.22})
    frame(fig, f'给路由器更多上下文，可选模型空间反而压缩到约 1/{1 / ratio:.0f}',
          f"SystemBench S12 · {v1['n_nodes']} 个语义节点 · 同一批节点在两种输入口径下的 band 判定"
          '（生产 band_for 规则现算，P2 soft-gate 0）',
          '来源：benchmarks/systembench/reports/band_coverage_v02.json（views.*.semantic_nodes.band_distribution / '
          'multi_model_eligible_rate，routing_context_compression）。\n'
          'R1 = routing_input 只给子任务描述（headline 口径，与生产子任务调用一致）；R2 = 给完整上下文（root goal + 描述，diagnostic 口径）。'
          'hard 带只有强模型合格，medium / easy 带三个模型都合格。',
          left=0.07, bottom=0.2, top=0.75)
    segs = (('easy', TEAL), ('medium', YELLOW), ('hard', RED))
    for x, dist in ((0, r1), (1, r2)):
        base = 0.0
        for band, col in segs:
            share = dist.get(band, 0) * 100
            if share > 0:
                a.bar(x, share, bottom=base, width=0.54, color=col, zorder=3)
            if share >= 8:
                a.text(x, base + share / 2, f'{share:.1f}%', ha='center', va='center',
                       fontsize=12, color=BG, fontweight='bold', zorder=4)
            base += share
    a.set_xticks([0, 1])
    a.set_xticklabels(['R1 · 只给子任务描述\n（headline 口径）', 'R2 · 给完整上下文\n（diagnostic 口径）'],
                      fontsize=11)
    a.tick_params(axis='x', length=0)
    a.set_ylim(0, 100)
    a.set_xlim(-0.6, 1.6)
    a.set_ylabel('节点占比 (%)')
    a.grid(axis='x', visible=False)
    a.legend(handles=[Patch(color=TEAL, label='easy 带'),
                      Patch(color=YELLOW, label='medium 带'),
                      Patch(color=RED, label='hard 带（只有强模型合格）')],
             loc='lower left', bbox_to_anchor=(0, 1.0), ncol=3, fontsize=10, labelcolor=NOTE)
    a.set_title(f'A · band 分布：hard 带占比 {r1["hard"] * 100:.1f}% → {r2["hard"] * 100:.1f}%',
                loc='left', fontsize=12, color=NOTE, pad=30, fontweight='bold')
    b.bar([0, 1], [e1, e2], width=0.46, color=[TEAL, SLATE], zorder=3)
    for x, e in ((0, e1), (1, e2)):
        b.text(x, e + 1.2, f'{e:.1f}%', ha='center', va='bottom', fontsize=13, color=NOTE,
               fontweight='bold')
    b.annotate('', xy=(0.80, e2 + 7), xytext=(0.20, e1 + 2),
               arrowprops=dict(arrowstyle='->', color=YELLOW, lw=2, ls='--'))
    b.text(1.03, (e1 + e2) / 2 + 2, f'× {ratio:.2f}', ha='center', va='center', fontsize=15,
           color=YELLOW, fontweight='bold')
    b.set_xticks([0, 1])
    b.set_xticklabels(['R1', 'R2'], fontsize=11)
    b.tick_params(axis='x', length=0)
    b.set_xlim(-0.6, 1.6)
    b.set_ylim(0, 58)
    b.set_ylabel('多模型可选的节点占比 (%)')
    b.set_xlabel('Routing Context Compression = Eligible(R2) / Eligible(R1)', fontsize=10)
    b.grid(axis='x', visible=False)
    panel(b, 'B · 路由器「有得选」的节点占比')
    save(fig, OUT / 's3_context_compression')


# ═══════════════════ s4 · 测试集构成 ═══════════════════
def s4_testset_composition() -> None:
    rep = J(V02)
    per = rep['per_dataset_p2']
    total = sum(v['n'] for v in per.values())
    groups = J(BENCH / 'routerbench/normalized/llmrouterbench/source_manifest.json')['scoring']['scorer_groups']
    short = {'aime': 'AIME', 'arcc': 'ARC-C', 'bbh': 'BBH', 'emorynlp': 'EmoryNLP', 'finqa': 'FinQA',
             'gpqa': 'GPQA', 'humaneval': 'HumanEval', 'kandk': 'K&K', 'korbench': 'KorBench',
             'livecodebench': 'LiveCodeBench', 'livemathbench': 'LiveMathBench', 'math500': 'MATH-500',
             'mathbench': 'MathBench', 'mbpp': 'MBPP', 'medqa': 'MedQA', 'meld': 'MELD',
             'mmlupro': 'MMLU-Pro', 'winogrande': 'WinoGrande', 'arenahard': 'Arena-Hard'}
    style = {'accuracy': (TEAL, 'accuracy 类（精确判定 0/1）'),
             'llm_judge': (YELLOW, 'LLM-judge 类（裁判给分）'), 'other': (GRAY, '其他')}
    items = []
    for ds, v in per.items():
        key = next((g for g, names in groups.items() if any(nm in ds for nm in names)), 'other')
        name = next((lab for k, lab in short.items() if ds.startswith(f'llmrb_{k}_')), ds)
        if name.startswith('Arena-Hard') and ds != 'llmrb_arenahard_test_v1':
            name = 'Arena-Hard ' + ds.split('arenahard_')[1].split('_test')[0].replace('_', ' ')
        items.append((name, v['n'], style[key][0], key))
    items.sort(key=lambda t: t[1])
    fig, ax = plt.subplots(figsize=(12.6, 7.2))
    frame(fig, f'冻结测试集由什么构成：{len(items)} 个数据集、{total:,} 道题',
          'RouterBench v0.2 test split（数据源 LLMRouterBench）· 哈希桶 20/80 切分 · seed 3407 · '
          '颜色 = 源数据的评分方式',
          '来源：benchmarks/routerbench/reports/v02_test_report.json（per_dataset_p2.n）；'
          'normalized/llmrouterbench/source_manifest.json（scoring.scorer_groups）。\n'
          'accuracy 类由源 benchmark 的评测器判定（答案精确匹配 / 代码单元测试）；LLM-judge 类沿用源裁判给分；'
          '全部为冻结查表，LLooM 不重跑、不重评。',
          left=0.175, bottom=0.135)
    ys = range(len(items))
    ax.barh(ys, [n for _, n, _, _ in items], height=0.66, color=[c for _, _, c, _ in items], zorder=3)
    for y, (_, n, _, _) in zip(ys, items):
        ax.text(n + total * 0.004, y, f'{n:,}  ({n / total * 100:.1f}%)', va='center', fontsize=9.5,
                color=NOTE)
    ax.set_yticks(list(ys))
    ax.set_yticklabels([name for name, _, _, _ in items], fontsize=10)
    ax.set_xlim(0, max(n for _, n, _, _ in items) * 1.19)
    ax.set_xlabel('测试题数')
    ax.grid(axis='y', visible=False)
    counts = Counter(key for *_, key in items)
    ax.legend(handles=[Patch(color=style[g][0], label=f'{style[g][1]} · {counts.get(g, 0)} 个数据集')
                       for g in ('accuracy', 'llm_judge', 'other') if counts.get(g, 0)],
              loc='lower left', bbox_to_anchor=(0, 1.0), ncol=3, fontsize=10, labelcolor=NOTE)
    save(fig, OUT / 's4_testset_composition')


# ═══════════════════ s5 · 语义层标注统计 ═══════════════════
def s5_semantic_annotation() -> None:
    cases = [json.loads(l) for l in (BENCH / 'systembench/cases/system_cases_v02.jsonl')
             .read_text(encoding='utf-8').split('\n') if l.strip()]
    sem = [c for c in cases if c.get('case_role') == 'headline_candidate']
    nodes = [n for c in sem for n in c['nodes']]
    n_all = len(nodes)
    # 拆分统计：权威来源 = s12_composite_split.json 的 splits 记录（node_key = case/父节点）。
    #   顶层记录（父节点是 planner 原始 id）= 原始复合职责子任务；
    #   二次记录（父节点带 _sN 后缀）= 拆出的子节点仍复合、再次拆分。
    #   注意 reports/s12_annotation_report.json 的 n_nodes 是拆分后的 175，不能当「拆分前」用。
    sp = J(BENCH / 'systembench/reports/s12_composite_split.json')['splits']
    child_nodes = lambda s: len((s.get('split') or {}).get('subtasks') or [])  # noqa: E731
    top = [s for s in sp if not re.search(r'_s\d+$', s['node_key'].rsplit('/', 1)[1])]
    second = [s for s in sp if re.search(r'_s\d+$', s['node_key'].rsplit('/', 1)[1])]
    split_children = sum(child_nodes(s) for s in sp)
    kept = n_all - split_children
    composite = len(top)
    raw_total = kept + composite
    # 与 case 文件交叉校验：带 split_provenance 的节点数必须等于拆分记录的子节点合计
    if sum(1 for n in nodes if n.get('split_provenance')) != split_children:
        raise SystemExit('s5: split_provenance 节点数与 s12_composite_split.json 不一致')
    zh = {'reasoning': '推理', 'verification': '验证', 'calculation': '计算', 'extraction': '抽取',
          'synthesis': '综合', 'transformation': '转换', 'classification': '分类',
          'search': '搜索', 'retrieval': '检索'}
    roles = Counter(n['semantic_role'] for n in nodes).most_common()
    dep = Counter(n['dependency_semantics'] for n in nodes)
    n_ind, n_dep = dep['independent'], dep['artifact_dependent']
    fig, (a, b, c) = plt.subplots(1, 3, figsize=(13, 5.9),
                                  gridspec_kw={'width_ratios': [1.15, 0.72, 1.25], 'wspace': 0.42})
    frame(fig, f'真实任务拆出来的子任务长什么样：{n_all} 个节点的标注统计',
          f'SystemBench S12 · {len(sem)} 个真实任务（PlanningBench）经生产 decomposition prompt 拆解 → '
          'LLM 预标注 + agent 复核（annotation spec v1）',
          '来源：benchmarks/systembench/cases/system_cases_v02.jsonl（nodes 的 semantic_role / dependency_semantics / split_provenance）\n'
          'benchmarks/systembench/reports/s12_composite_split.json（splits 记录：哪些子任务被拆分、各拆成几个）\n'
          '复合职责节点 = 一个子任务里并列了多种职责（如「计算并验证」），按 spec 拆成多个单一职责节点后才可进入 headline。',
          left=0.125, right=0.97, bottom=0.235)
    ys = list(range(len(roles)))[::-1]
    a.barh(ys, [n for _, n in roles], height=0.64, color=TEAL, zorder=3)
    for y, (_, n) in zip(ys, roles):
        a.text(n + 0.8, y, str(n), va='center', fontsize=10.5, color=NOTE)
    a.set_yticks(ys)
    a.set_yticklabels([f'{zh.get(r, r)} {r}' for r, _ in roles], fontsize=10)
    a.set_xlim(0, max(n for _, n in roles) * 1.14)
    a.set_xlabel('节点数')
    a.grid(axis='x')
    a.grid(axis='y', visible=False)
    panel(a, 'A · 语义角色：推理、验证、计算最多')
    wedges, _ = b.pie([n_ind, n_dep], colors=[TEAL, YELLOW], startangle=90, counterclock=False,
                      wedgeprops=dict(width=0.36, edgecolor=PANEL, linewidth=2))
    b.text(0, 0.10, f'{n_all}', ha='center', va='center', fontsize=22, color=NOTE, fontweight='bold')
    b.text(0, -0.20, '节点', ha='center', va='center', fontsize=10.5, color=TICK)
    b.text(0, -1.32, f'独立节点 {n_ind}（{n_ind / n_all * 100:.1f}%）', ha='center', fontsize=10.5,
           color=TEAL, fontweight='bold')
    b.text(0, -1.50, '不依赖上游产物 → L1 矩阵', ha='center', fontsize=9.5, color=TICK)
    b.text(0, -1.76, f'依赖上游产物 {n_dep}（{n_dep / n_all * 100:.1f}%）', ha='center', fontsize=10.5,
           color=YELLOW, fontweight='bold')
    b.text(0, -1.94, '需要前面的结果才能做 → L2 矩阵', ha='center', fontsize=9.5, color=TICK)
    b.set_ylim(-2.1, 1.15)
    b.set_title('B · 依赖关系', loc='left', fontsize=12, color=NOTE, pad=10)
    rows = [(1, [(kept, TEAL, str(kept)),
                 (composite, RED, f'{composite}（{composite / raw_total * 100:.1f}%）')]),
            (0, [(kept, TEAL, str(kept)), (split_children, YELLOW, str(split_children))])]
    for y, segs in rows:
        left = 0
        for n, col, _txt in segs:
            c.barh(y, n, left=left, height=0.5, color=col, zorder=3)
            left += n
    # 拆分前：104 的标签在段内；复合段太窄（22），标签放到条外
    c.text(kept / 2, 1, str(kept), ha='center', va='center', fontsize=10.5, color=BG,
           fontweight='bold', zorder=4)
    c.text(raw_total + 4, 1, f'{composite}（{composite / raw_total * 100:.1f}%）', ha='left',
           va='center', fontsize=10.5, color=RED, fontweight='bold')
    # 拆分后：两段都够宽，标签都在段内
    c.text(kept / 2, 0, str(kept), ha='center', va='center', fontsize=10.5, color=BG,
           fontweight='bold', zorder=4)
    c.text(kept + split_children / 2, 0, str(split_children), ha='center', va='center',
           fontsize=10.5, color=BG, fontweight='bold', zorder=4)
    c.set_yticks([1, 0])
    c.set_yticklabels([f'拆分前\n（共 {raw_total} 个）', f'拆分后\n（共 {n_all} 个）'], fontsize=10)
    c.tick_params(axis='y', length=0)
    c.set_xlim(0, n_all * 1.06)
    c.set_ylim(-1.1, 1.95)
    c.set_xlabel('节点数')
    c.grid(axis='y', visible=False)
    c.text(n_all * 0.5, 1.72, f'{composite} 个复合职责子任务 → 拆成 {split_children} 个单一职责子任务',
           ha='center', va='center', fontsize=10, color=NOTE)
    c.text(n_all * 0.5, -0.60, f'净增 {split_children - composite} 个节点：{raw_total} → {n_all}',
           ha='center', va='center', fontsize=9.5, color=TICK)
    c.text(n_all * 0.5, -0.88, f'共 {len(sp)} 次拆分（{len(second)} 个拆出的子节点仍复合，做了二次拆分）',
           ha='center', va='center', fontsize=9.5, color=TICK)
    c.legend(handles=[Patch(color=TEAL, label='单一职责'),
                      Patch(color=RED, label='复合职责'),
                      Patch(color=YELLOW, label='拆分出的原子节点')],
             loc='center', ncol=3, fontsize=9.5, labelcolor=NOTE, handlelength=1.1,
             columnspacing=1.2, handletextpad=0.5)
    panel(c, 'C · 职责原子性')
    save(fig, OUT / 's5_semantic_annotation')


# ═══════════════════ s6 · L1 矩阵描述统计热图 ═══════════════════
def s6_l1_role_heatmap() -> None:
    cells = [json.loads(l) for l in (BENCH / 'systembench/matrices/semantic_outcomes_l1.jsonl')
             .read_text(encoding='utf-8').split('\n') if l.strip()]
    zh = {'extraction': '抽取', 'reasoning': '推理', 'verification': '验证', 'calculation': '计算',
          'classification': '分类'}
    tiers = ('weak', 'mid', 'strong')
    per_node = Counter((c['system_case_id'], c['node_id']) for c in cells if c['tier'] == 'weak')
    role_of = {}
    for c in cells:
        role_of[(c['system_case_id'], c['node_id'])] = c['semantic_role']
    n_by_role = Counter(role_of[k] for k in per_node)
    order = [r for r, _ in n_by_role.most_common()]
    agg = defaultdict(list)
    for c in cells:
        if c['judge_score'] is not None:
            agg[(c['semantic_role'], c['tier'], c['generation_profile'])].append(c['judge_score'])
    mean = lambda role, t, pf: sum(agg[(role, t, pf)]) / len(agg[(role, t, pf)])  # noqa: E731
    n_trunc = sum(1 for c in cells if c['validity'] == 'truncated')
    judges = sorted(Counter(c['judge_model'] for c in cells if c['judge_status'] == 'ok').items(),
                    key=lambda kv: -kv[1])
    cmap = LinearSegmentedColormap.from_list('lloom', [PANEL, '#2b7a78', TEAL, '#eafff5'])
    fig, axes = plt.subplots(1, 2, figsize=(12.6, 6.2), gridspec_kw={'wspace': 0.1})
    frame(fig, '语义矩阵长什么样：角色 × 模型 × 输出预算下的平均得分（描述统计）',
          f'SystemBench S12 · L1 矩阵 {len(per_node)} 个独立节点 × 3 个模型 × 2 档输出预算 = {len(cells)} 格 · '
          '行标签括号内为节点数 · 模型身份与评分裁判中途更换过，仅供诊断',
          '来源：benchmarks/systembench/matrices/semantic_outcomes_l1.jsonl（judge_score 按 role / tier / generation_profile 聚合）。\n'
          'weak = qwen3.6-flash、mid = qwen3.7-plus（替换了额度耗尽的 qwen3.6-plus）、strong = qwen3.6-max-preview；'
          f'裁判 {" + ".join(f"{j}（{n} 格有效评分）" for j, n in judges)}，rubric v3。\n'
          f'EXPLORATORY：样本小、身份异质、{n_trunc}/{len(cells)} 格被截断——只描述「矩阵长什么样」，不构成模型排行榜。',
          left=0.19, right=0.935, bottom=0.30)
    rows = order + ['__all__']
    labels = [f'{zh.get(r, r)} {r}（n={n_by_role[r]}）' for r in order] + [f'全部角色（n={len(per_node)}）']
    for idx, (ax, pf, title) in enumerate(zip(axes, ('P1536', 'P4096'),
                                               (f'P1536 · 输出预算 1,536 token',
                                                f'P4096 · 输出预算 4,096 token'))):
        mat = []
        for r in rows:
            mat.append([mean(r, t, pf) if r != '__all__'
                        else sum(c['judge_score'] for c in cells if c['generation_profile'] == pf
                                 and c['tier'] == t and c['judge_score'] is not None)
                        / max(1, sum(1 for c in cells if c['generation_profile'] == pf
                                     and c['tier'] == t and c['judge_score'] is not None))
                        for t in tiers])
        ax.imshow(mat, cmap=cmap, vmin=0, vmax=1, aspect='auto')
        for i, row in enumerate(mat):
            for j, val in enumerate(row):
                ax.text(j, i, f'{val:.2f}', ha='center', va='center', fontsize=11,
                        color=(BG if val > 0.52 else NOTE), fontweight='bold')
        ax.set_xticks(range(3))
        ax.set_xticklabels(['weak\nqwen3.6-flash', 'mid\nqwen3.7-plus', 'strong\nqwen3.6-max'],
                           fontsize=9.5)
        ax.tick_params(axis='x', length=0)
        ax.set_yticks(range(len(rows)))
        ax.set_yticklabels(labels if idx == 0 else [], fontsize=10)   # 右图与左图同行，不重复画行标签
        ax.tick_params(axis='y', length=0)
        ax.grid(False)
        ax.axhline(len(rows) - 1.5, color=NOTE, lw=1.4)
        ax.set_title(title, loc='left', fontsize=12, color=NOTE, pad=10, fontweight='bold')
        if idx == 0:
            ax.get_yticklabels()[-1].set_fontweight('bold')
            ax.get_yticklabels()[-1].set_color(YELLOW)
    cax = fig.add_axes([0.19, 0.172, 0.745, 0.013])
    cb = fig.colorbar(plt.cm.ScalarMappable(cmap=cmap, norm=plt.Normalize(0, 1)), cax=cax,
                      orientation='horizontal')
    cb.set_label('平均 judge 分（0 = 未完成，1 = 完全满足任务要求）', fontsize=9.5, color=TICK)
    cb.ax.tick_params(labelsize=8.5, colors=TICK)
    cb.outline.set_edgecolor(SLATE)
    save(fig, OUT / 's6_l1_role_heatmap')


if __name__ == '__main__':
    use()
    want = set(sys.argv[1:])
    for name, fn in (('s1', s1_router_selection), ('s2', s2_router_vs_random),
                     ('s3', s3_context_compression), ('s4', s4_testset_composition),
                     ('s5', s5_semantic_annotation), ('s6', s6_l1_role_heatmap)):
        if not want or name in want:
            fn()

#!/usr/bin/env python3
"""render_schematics.py — PPT 用示意图（4 张，中文标注，原始三图的样式令牌）。

内容全部来自冻结数据（真实 case、真实 band、真实模型分配）；图中数字在生成时
从冻结文件核对。冻结层不触碰。用法（仓库根目录，需 matplotlib）：
  python benchmarks/showcase/figures/candidates/A/render_schematics.py [d1 d2 d3 d4]
"""
from __future__ import annotations

import sys
from pathlib import Path

import matplotlib.pyplot as plt
from matplotlib.patches import Circle, FancyArrowPatch, FancyBboxPatch, Rectangle

from lloom_style import (BG, GRAY, NOTE, PANEL, PURPLE, RED, SLATE, TEAL, TICK,
                         YELLOW, J, save, use)

OUT = Path(__file__).resolve().parent / 'schematics'
R7 = {'weak': 'deephermes-3-8B', 'mid': 'r1-distill-7B', 'strong': 'intern-s1-mini'}
TIERCOL = {'weak': TEAL, 'mid': YELLOW, 'strong': RED}
BANDCOL = {'easy': TEAL, 'medium': YELLOW, 'hard': RED}


def box(ax, x, y, w, h, text, face=PANEL, ec=SLATE, fs=11, weight='normal', tc=NOTE,
        ls='-', lw=1.1, radius=0.02, zorder=3):
    ax.add_patch(FancyBboxPatch((x, y), w, h, boxstyle=f'round,pad=0.008,rounding_size={radius}',
                                facecolor=face, edgecolor=ec, linewidth=lw, linestyle=ls, zorder=zorder))
    ax.text(x + w / 2, y + h / 2, text, ha='center', va='center', fontsize=fs, color=tc,
            fontweight=weight, zorder=zorder + 1, linespacing=1.45)


def arrow(ax, x0, y0, x1, y1, col=SLATE, lw=1.6, style='-|>', ls='-', zorder=2):
    ax.add_patch(FancyArrowPatch((x0, y0), (x1, y1), arrowstyle=style, color=col,
                                 lw=lw, linestyle=ls, mutation_scale=16, zorder=zorder))


def header(fig, title: str, sub: str) -> None:
    fig.text(0.012, 0.985, title, fontsize=15.5, fontweight='bold', color=NOTE, ha='left', va='top')
    fig.text(0.012, 0.925, sub, fontsize=11, color=TICK, ha='left', va='top')


def legend_tier(ax, x, y, items, fs=9.5):
    for i, (col, label) in enumerate(items):
        ax.add_patch(Rectangle((x + i * 0.24, y), 0.018, 0.032, facecolor=col, edgecolor='none'))
        ax.text(x + i * 0.24 + 0.024, y + 0.016, label, fontsize=fs, color=NOTE, va='center')


# ═══════════════ d1 · 三层评测体系 ═══════════════
def d1_tracks() -> None:
    fig, ax = plt.subplots(figsize=(12.8, 6.4))
    ax.axis('off')
    ax.set_xlim(0, 1)
    ax.set_ylim(0, 1)
    header(fig, 'LLooM 的三层评测体系：从「选一个模型」到「编排整个工作流」',
           '三条轨道分别回答一个层次的问题，各自冻结、各自统计，不合并成一个大分数')
    rows = [
        ('L1 · query 级', 'RouterBench v0.2（FROZEN）', TEAL,
         '「这道题该派给哪个模型？」',
         '12,345 道冻结题 · P2 省 13.46% 成本、质量不降\n实例级 paired bootstrap B=10k',
         '限制：Best Single 点估计仍支配 P2'),
        ('L2 · workflow 级', 'SystemBench v0.1（FROZEN）', YELLOW,
         '「把步骤串成工作流后，省多少？」',
         '80 case / 327 节点冻结回放 · 路由再省 14.95%\n并行调度把模拟 makespan 2185→500ms',
         '限制：completion 是 replay 判定；makespan 是仿真'),
        ('L3 · 语义级', 'S12 Semantic Snapshot（EXPLORATORY）', RED,
         '「真实拆出的子任务上会怎样？」',
         '175 节点 · L1 矩阵 198 cells 全采 · L2 119/180 partial\n发现：输出预算 / 上下文口径都会改变路由空间',
         '限制：混身份 + 高截断 → 只做诊断，不做排行榜'),
    ]
    y = 0.755
    for tag, name, col, q, facts, limit in rows:
        ax.add_patch(Rectangle((0.03, y - 0.005), 0.155, 0.155, facecolor=col, alpha=0.18,
                               edgecolor=col, lw=1.4, zorder=3))
        ax.text(0.1075, y + 0.072, tag.split(' · ')[0], ha='center', va='center', fontsize=17,
                color=col, fontweight='bold', zorder=4)
        ax.text(0.1075, y + 0.022, tag.split(' · ')[1], ha='center', va='center', fontsize=10.5,
                color=NOTE, zorder=4)
        box(ax, 0.215, y, 0.20, 0.145, f'{name}\n\n{q}', face=PANEL, ec=col, fs=10.5, tc=NOTE)
        box(ax, 0.445, y, 0.315, 0.145, facts, face=PANEL, ec=SLATE, fs=10.5, tc=NOTE)
        box(ax, 0.79, y, 0.185, 0.145, limit, face=PANEL, ec=SLATE, fs=10, tc=TICK)
        if y > 0.2:
            arrow(ax, 0.1075, y - 0.01, 0.1075, y - 0.072, col=SLATE, lw=1.5)
            ax.text(0.13, y - 0.045, '真实拆解出的子任务', fontsize=9.5, color=TICK, va='center')
        y -= 0.255
    for x, t in ((0.295, '轨道'), (0.60, '核心数字'), (0.88, '诚实边界')):
        ax.text(x, 0.935, t, ha='center', fontsize=11, color=TICK)
    legend_tier(ax, 0.03, 0.045, [(TEAL, 'FROZEN = 冻结主证据，可对外引用'),
                                  (YELLOW, 'FROZEN = 冻结主证据'),
                                  (RED, 'EXPLORATORY = 诊断性证据，不做排行榜')])
    save(fig, OUT / 'd1_three_tracks')


# ═══════════════ d2 · 一次真实路由的完整生命周期 ═══════════════
def d2_lifecycle() -> None:
    # demo case sb_v02_sem_030 的真实数据（case 文件 + 2026-11-23 route-batch 复算核对）
    goal = ('真实任务（sb_v02_sem_030）：连锁药房 6 家门店统一切换新网络与价签系统，'
            '产出 08:00–16:00 的调度方案')
    nodes = [
        ('nC1  抽取', '从资料提取门店 /\n设备 / 人员约束', 'independent', 'hard', 'intern-s1-mini\n(强模型)', RED, None),
        ('nC2  搜索', '检索网络与价签\n切换的操作要求', '← nC1', 'medium', 'deephermes-3-8B\n(弱模型)', TEAL, ['nC1']),
        ('nC3  推理', '综合约束排时间线\n与跨店转场顺序', '← nC1, nC2', 'hard', 'intern-s1-mini\n(强模型)', RED, ['nC1', 'nC2']),
        ('nC4  验证', '核查方案可行性\n（3 个子步骤）', '← nC1–nC3', 'hard×3', 'intern-s1-mini\n(强模型)', RED, ['nC1', 'nC2', 'nC3']),
    ]
    fig, ax = plt.subplots(figsize=(13.2, 6.8))
    ax.axis('off')
    ax.set_xlim(0, 1)
    ax.set_ylim(0, 1)
    header(fig, '一个节点从诞生到打分的完整生命周期（真实案例 sb_v02_sem_030）',
           goal + ' · band 与模型选择为 2026-11-23 用生产路由器（bench::route_single → router::plan）对冻结 case 复算的结果')
    # ── 上段：四个阶段横排（每段两行说明，互不重叠）──
    yh = 0.855
    stages = [('① 拆解', '生产 decomposition prompt，\n把用户目标拆成子任务'),
              ('② 标注', '语义角色 / 依赖关系 /\nartifact 契约（spec v1）'),
              ('③ 路由', 'R1 描述 → band_for → 带内选模\n（决策真源 = 生产 plan()）'),
              ('④ 执行与评分', 'frozen 查表（v0.1）/ 实采 +\nrubric v3 裁判打分（S12）')]
    x = 0.03
    for i, (t, d) in enumerate(stages):
        ax.text(x, yh, t, fontsize=12.5, color=YELLOW, fontweight='bold', va='top')
        ax.text(x, yh - 0.030, d, fontsize=9.5, color=TICK, va='top', linespacing=1.5)
        if i < 3:
            arrow(ax, x + 0.168, yh - 0.018, x + 0.218, yh - 0.018, col=SLATE, lw=1.8)
        x += 0.235
    ax.text(0.5, 0.665, '↓ 拆解产物：4 个原始子任务（下图为各自的路由结果）', ha='center',
            fontsize=11, color=TICK)
    y0 = 0.44
    xs = [0.03, 0.275, 0.52, 0.765]
    for (tag, desc, dep, band, model, mcol, _cons), x in zip(nodes, xs):
        box(ax, x, y0, 0.20, 0.135, f'{tag}\n{desc}', face=PANEL, ec=SLATE, fs=9.5)
        ax.text(x, y0 + 0.145, dep, fontsize=8, color=TICK, va='bottom')
        ax.add_patch(FancyBboxPatch((x + 0.014, y0 - 0.062), 0.075, 0.05,
                                    boxstyle='round,pad=0.006,rounding_size=0.008',
                                    facecolor=BANDCOL['hard' if band.startswith('hard') else 'medium'],
                                    alpha=0.85, zorder=4))
        ax.text(x + 0.0515, y0 - 0.037, f'band {band}', ha='center', va='center', fontsize=8.5,
                color=BG, fontweight='bold', zorder=5)
        box(ax, x + 0.014, y0 - 0.165, 0.172, 0.078, model, face=PANEL, ec=mcol, fs=9, tc=mcol)
        arrow(ax, x + 0.0515, y0 - 0.014, x + 0.0515, y0 - 0.088, col=SLATE, lw=1.3)
        arrow(ax, x + 0.0515, y0 - 0.168, x + 0.0515, y0 - 0.208, col=SLATE, lw=1.3)
    ax.text(0.5, y0 - 0.265, '⑥ 聚合：工作流完成 = 全部必需节点成功 + 依赖满足 + 无非法并行',
            ha='center', fontsize=11.5, color=NOTE, fontweight='bold')
    box(ax, 0.345, y0 - 0.425, 0.31, 0.105,
        '工作流结果 = 逐节点 outcome 聚合\n（成本求和 · completion 判定 · P1–P11 归因）',
        face=PANEL, ec=TEAL, fs=10)
    arrow(ax, 0.5, y0 - 0.283, 0.5, y0 - 0.318, col=TEAL, lw=1.6)
    # 图例竖排（左下角空隙），避免与聚合框相撞
    for i, (col, label) in enumerate([(TEAL, 'weak · deephermes-3-8B · 0.000074 美元/题'),
                                      (YELLOW, 'mid · r1-distill-7B · 0.000437 美元/题'),
                                      (RED, 'strong · intern-s1-mini · 0.000946 美元/题')]):
        ax.add_patch(Rectangle((0.035, 0.155 - i * 0.042), 0.016, 0.022, facecolor=col,
                               edgecolor='none'))
        ax.text(0.058, 0.166 - i * 0.042, label, fontsize=9.5, color=NOTE, va='center')
    ax.text(0.035, 0.040, '来源：benchmarks/systembench/cases/system_cases_v02.jsonl（case 结构 / band_R1 见 '
                          'showcase/audit/demo_case_sb_v02_sem_030.json）\n模型分配 = route-batch 复算 · '
                          '单价 = model_pool_native.yaml v2',
            fontsize=8.5, color=TICK, va='top')
    save(fig, OUT / 'd2_lifecycle')


# ═══════════════ d3 · 证据生产流水线 ═══════════════
def d3_pipeline() -> None:
    fig, ax = plt.subplots(figsize=(13.2, 6.2))
    ax.axis('off')
    ax.set_xlim(0, 1)
    ax.set_ylim(0, 1)
    header(fig, '每一条 headline 数字都是这条流水线生产出来的',
           '五个环节全部确定性、可复算；任何一环的口径变更 = 新 benchmark identity（禁止静默改冻结结果）')
    steps = [
        ('① 数据导入', TEAL, 'LLMRouterBench tar.gz\nsha256 门控\n541,152 条得分\n双轨 raw/normalized'),
        ('② 确定性切分', TEAL, '哈希桶 20/80\nseed 3407\n官方 split 保留\n跨机可复现'),
        ('③ 选池定策', TEAL, 'calibration-only\ntournament\n→ R7 池 + P2 soft gate\n→ v0.2 冻结（七 hash）'),
        ('④ exact binding', YELLOW, '节点 prompt 与源 query\n逐字相等（prompt_hash）\n模糊/相似绑定\n= Gate 不通过'),
        ('⑤ 冻结回放', YELLOW, 'outcome 查表\n零新推理\n「先缓存再展示」\n图表离线可再生'),
    ]
    x = 0.025
    for i, (tag, col, body) in enumerate(steps):
        box(ax, x, 0.52, 0.175, 0.30, f'{tag}\n\n{body}', face=PANEL, ec=col, fs=9.8)
        if i < 4:
            arrow(ax, x + 0.178, 0.67, x + 0.205, 0.67, col=NOTE, lw=1.8)
        x += 0.206
    ax.text(0.5, 0.425, '↓ 同一条流水线的两个产物', ha='center', fontsize=11.5, color=NOTE)
    box(ax, 0.06, 0.13, 0.40, 0.22,
        'RouterBench v0.2（query 级）\n12,345 冻结题 · 六基线 + 匹配随机对照\n'
        '→ CI：saving 13.46% [12.20, 14.73]\n→ 对照：比随机分派高 2.52 / 1.14pp',
        face=PANEL, ec=TEAL, fs=10.5)
    box(ax, 0.54, 0.13, 0.40, 0.22,
        'SystemBench v0.1（workflow 级）\n327 节点冻结回放 + 确定性调度\n'
        '→ CI：workflow cost −14.95% [−26.59, −5.16]\n→ 对照：completion 不变，只省成本',
        face=PANEL, ec=TEAL, fs=10.5)
    arrow(ax, 0.5, 0.42, 0.26, 0.37, col=TEAL, lw=1.6)
    arrow(ax, 0.5, 0.42, 0.74, 0.37, col=TEAL, lw=1.6)
    ax.text(0.03, 0.055, '验证入口：replay_check.py（31 项数字级校验）· make replay（doctor + replay）· '
                         'CI bench-replay.yml 自动跑', fontsize=10, color=TICK)
    ax.text(0.03, 0.022, '来源：benchmarks/routerbench/normalized/*/source_manifest.json（row_counts / split）· '
                         'benchmarks/Makefile · .github/workflows/bench-replay.yml',
            fontsize=8.5, color=TICK)
    save(fig, OUT / 'd3_pipeline')


# ═══════════════ d4 · 证据分级 ═══════════════
def d4_tiers() -> None:
    fig, ax = plt.subplots(figsize=(12.8, 6.0))
    ax.axis('off')
    ax.set_xlim(0, 1)
    ax.set_ylim(0, 1)
    header(fig, '证据分级：每个数字都必须携带自己的「可信度标签」',
           '同一份实验产物，按「冻结程度 + 身份同质性」分成四档；越往上越能对外引用，越往下越只能内部参考')
    tiers = [
        ('TIER A', TEAL, '冻结主证据', '可对外引用',
         'RouterBench v0.2 · SystemBench v0.1',
         '冻结 + 哈希锁定 + CI 可复算；\n数字进主报告与核心图'),
        ('TIER B', YELLOW, '诊断性发现', '标 exploratory',
         'S11 atomicity 17.5% · 协议敏感性 probe ·\nL1 分层视图（角色 × 模型 × 预算）',
         '有真实数据但协议异质 / 样本小；\n可讲发现，不做排行榜'),
        ('TIER C', RED, 'Partial 存档', 'NOT FOR HEADLINE',
         'S12.6-B L2：119/180 输出、49 已评分',
         '缺失与额度中断相关（非随机）；\n只出 coverage 表，不与 L1 合并'),
        ('TIER D', SLATE, '未测', '仅列 future work',
         '真实 artifact 传播的 E2E 成功率 ·\nlive 工具延迟 / 花费',
         '当前没有任何证据；\n禁止暗示已验证'),
    ]
    y = 0.72
    for tag, col, name, use_, items, rule in tiers:
        ax.add_patch(FancyBboxPatch((0.03, y - 0.005), 0.94, 0.16,
                                    boxstyle='round,pad=0.008,rounding_size=0.012',
                                    facecolor=PANEL, edgecolor=col, lw=1.4, zorder=3))
        ax.text(0.055, y + 0.075, tag, fontsize=14, color=col, fontweight='bold', va='center', zorder=4)
        ax.text(0.145, y + 0.075, name, fontsize=12.5, color=NOTE, fontweight='bold', va='center', zorder=4)
        ax.text(0.285, y + 0.075, use_, fontsize=10.5, color=col, va='center', zorder=4)
        ax.text(0.44, y + 0.075, items, fontsize=10, color=NOTE, va='center', zorder=4)
        ax.text(0.44, y + 0.018, rule, fontsize=9.5, color=TICK, va='center', zorder=4)
        y -= 0.21
    arrow(ax, 0.05, 0.90, 0.05, 0.10, col=SLATE, lw=2)
    ax.text(0.022, 0.50, '可信度', rotation=90, fontsize=10, color=TICK, ha='center', va='center')
    ax.text(0.03, 0.012, '规则来源：benchmarks/showcase/claims_and_limits.md（C1–C7 可引用声明 + 7 条禁用表述）· '
                        'benchmark_contract.json（guardrails）· 32 号决策 §四',
            fontsize=8.5, color=TICK)
    save(fig, OUT / 'd4_evidence_tiers')


if __name__ == '__main__':
    use()
    want = set(sys.argv[1:])
    for name, fn in (('d1', d1_tracks), ('d2', d2_lifecycle), ('d3', d3_pipeline), ('d4', d4_tiers)):
        if not want or name in want:
            fn()

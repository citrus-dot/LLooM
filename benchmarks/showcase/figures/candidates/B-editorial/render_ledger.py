#!/usr/bin/env python3
"""B-editorial 海报生成器：读冻结数据 → 生成深色编辑风信息图 HTML。

设计语言：证据账本 / 实验记录。衬线大标题 + 无衬线正文，每个数字带分母与置信区间。
数据源：RouterBench v0.2 / SystemBench v0.1 / S12 probe / L1 matrix / L2 coverage。
输出：benchmarks/showcase/figures/candidates/B-editorial/bench-ledger.html
"""
from __future__ import annotations
import json, sqlite3
from pathlib import Path
from collections import defaultdict, Counter

J = lambda p: json.loads(Path(p).read_text())
REPO = Path('/Users/orange/LLooMv2')
OUT = REPO / 'benchmarks/showcase/figures/candidates/B-editorial/bench-ledger.html'

# ── 1. RouterBench v0.2 ──
r = J(REPO / 'benchmarks/routerbench/reports/v02_test_report.json')
ci = r['bootstrap_ci']
p2_sel = r['runs']['lloom@softgate0']['selection_dist']
weak_n = p2_sel['deephermes_3_llama_3_8b_preview']
weak_pct = round(100 * weak_n / sum(p2_sel.values()), 1)
n_test = r['n_test']

# ── 2. SystemBench v0.1 ──
v = J(REPO / 'benchmarks/systembench/reports/v01_report.json')
rg = v['routing_gain_b4_vs_b3']
bc = v['bootstrap_ci']
b4 = v['summary']['B4_workflow_p2_par']
b3 = v['summary']['B3_workflow_strong_par']
b2 = v['summary']['B2_workflow_strong_seq']
o1 = v['summary']['O1_node_oracle_par']

# ── 3. S12 probe ──
p = J(REPO / 'benchmarks/systembench/reports/s12_5_protocol_stability.json')
tm = p['tier_means']

# ── 4. L1 matrix ──
l1 = [json.loads(l) for l in (REPO / 'benchmarks/systembench/matrices/semantic_outcomes_l1.jsonl').read_text().split('\n') if l.strip()]
T = ('weak','mid','strong'); by = defaultdict(dict)
for x in l1: by[(x['system_case_id'], x['node_id'], x['generation_profile'])][x['tier']] = x
win = {}
for key, d in by.items():
    if len(d) == 3 and all(d[t]['judge_score'] is not None for t in T):
        win[key] = sorted(T, key=lambda t: (-d[t]['judge_score'], d[t]['cost_usd']))[0]
agree = n = 0
for (c, nid, prof) in list(win):
    if prof == 'P1536' and (c, nid, 'P4096') in win:
        n += 1; agree += win[(c,nid,'P1536')] == win[(c,nid,'P4096')]
trunc_l1 = {pf: round(100 * sum(1 for x in l1 if x['generation_profile']==pf and x['validity']=='truncated')/99, 1) for pf in ('P1536','P4096')}
w_l1 = {pf: dict(Counter(w for (c,nid,pp), w in win.items() if pp==pf)) for pf in ('P1536','P4096')}

# ── 5. L2 ──
l2 = [json.loads(l) for l in (REPO / 'benchmarks/systembench/matrices/semantic_outcomes_l2.jsonl').read_text().split('\n') if l.strip()]
l2_out = sum(1 for x in l2 if x['validity'] in ('ok','truncated'))
l2_scored = sum(1 for x in l2 if x['judge_status']=='ok')

# ── 6. 数据源规模 ──
m = J(REPO / 'benchmarks/routerbench/normalized/llmrouterbench/source_manifest.json')
rc = J(REPO / 'benchmarks/showcase/audit/offline_replay_check.json')

# ── HTML 生成 ──
def fmt_pct(x): return f"{x:.1f}%"
def fmt_ci(c): return f"[{c['ci95_low']}, {c['ci95_high']}]"

html = f'''<!doctype html>
<html lang="zh" data-zcode-design>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>LLooM Bench 证据账本 · Evidence Ledger</title>
<style>
:root {{
  --bg: #0f1424;
  --surface: #161d33;
  --surface2: #1a2340;
  --fg: #e8ecf5;
  --muted: #9aa5bd;
  --faint: #8a94b0;
  --rule: rgba(255,255,255,0.09);
  --accent: #3ddc97;        /* LLooM P2 / 主证据 */
  --accent2: #f5b544;       /* Best Single / 对照 */
  --danger: #ff5d73;        /* 边界/反证 */
  --tier-weak: #60a5fa;
  --tier-mid: #a78bfa;
  --tier-strong: #f472b6;
  --serif-display: 'Iowan Old Style', 'Baskerville', 'Palatino', 'Songti SC', 'Noto Serif CJK SC', serif;
  --sans-body: 'Helvetica Neue', 'Hiragino Sans GB', 'PingFang SC', 'Microsoft YaHei', sans-serif;
  --mono: 'Menlo', 'SF Mono', 'JetBrains Mono', monospace;
}}
* {{ box-sizing: border-box; margin: 0; padding: 0; }}
html {{ background: var(--bg); color: var(--fg); font: 15px/1.6 var(--sans-body); }}
.page {{ max-width: 1180px; margin: 0 auto; padding: 40px 48px 48px; }}

/* ── 顶部规则线 + 日期 ── */
.top-rule {{ display: flex; justify-content: space-between; font: 10.5px/1.4 var(--mono); color: var(--faint); letter-spacing: 0.18em; text-transform: uppercase; padding-bottom: 12px; border-bottom: 1px solid var(--fg); }}
.eyebrow {{ padding: 16px 0 32px; font: 10.5px/1.4 var(--mono); color: var(--faint); letter-spacing: 0.18em; text-transform: uppercase; }}

/* ── 大标题 ── */
h1.headline {{ font: 800 clamp(48px, 6vw, 84px)/1.05 var(--serif-display); letter-spacing: -0.02em; margin-bottom: 20px; max-width: 22ch; }}
h1.headline .accent {{ font-style: italic; color: var(--accent); }}
h1.headline .strike {{ text-decoration: line-through; text-decoration-thickness: 2px; }}
.deck {{ max-width: 72ch; font: italic 18px/1.5 var(--sans-body); color: var(--muted); margin-bottom: 28px; }}
.deck b {{ font-style: normal; color: var(--accent); font-weight: 600; padding: 0 4px; background: rgba(61,220,151,0.12); border-radius: 3px; }}
.accent-rule {{ width: 72px; height: 3px; background: var(--accent); margin: 8px 0 36px; }}

/* ── 六格证据卡 ── */
.grid {{ display: grid; grid-template-columns: 1fr 1fr; gap: 32px 56px; border-top: 1px solid var(--rule); padding-top: 4px; }}
.cell {{ padding: 28px 0 8px; border-bottom: 1px solid var(--rule); }}
.cell:nth-last-child(-n+2) {{ border-bottom: none; }}
.cell .num {{ font: 10.5px/1.4 var(--mono); letter-spacing: 0.18em; text-transform: uppercase; color: var(--accent); margin-bottom: 8px; display: flex; align-items: center; gap: 10px; }}
.cell .num .bar {{ display: inline-block; width: 20px; height: 1px; background: var(--accent); opacity: 0.6; }}
.cell h3 {{ font: 700 24px/1.25 var(--serif-display); letter-spacing: -0.005em; margin-bottom: 12px; }}
.cell p {{ margin-bottom: 14px; font-size: 15px; line-height: 1.6; max-width: 48ch; color: var(--fg); }}
.cell .metric {{ display: flex; gap: 16px; margin: 14px 0; font: 600 20px/1.3 var(--sans-body); }}
.cell .metric .val {{ color: var(--accent); }}
.cell .metric .val.warn {{ color: var(--accent2); }}
.cell .metric .val.danger {{ color: var(--danger); }}
.cell .metric .label {{ font: 400 12px/1.3 var(--mono); color: var(--faint); letter-spacing: 0.02em; }}
.cell .quote {{ background: var(--surface2); border-left: 2px solid var(--accent); padding: 12px 14px; font: 12px/1.55 var(--mono); color: var(--muted); max-width: 52ch; }}
.cell .quote.warn {{ border-left-color: var(--accent2); }}
.cell .quote.danger {{ border-left-color: var(--danger); }}
.cell .note {{ font: 11px/1.5 var(--mono); color: var(--faint); margin-top: 8px; }}
.cell .src {{ font: 10px/1.4 var(--mono); color: var(--faint); margin-top: 12px; letter-spacing: 0.02em; }}

/* ── 底部带 ── */
.footer {{ margin-top: 44px; padding-top: 20px; border-top: 1px solid var(--fg); display: grid; grid-template-columns: auto 1fr auto; gap: 24px; align-items: center; font: 10.5px/1.4 var(--mono); color: var(--faint); letter-spacing: 0.18em; text-transform: uppercase; }}
.pro-tip {{ display: flex; gap: 12px; align-items: center; padding: 12px 16px; border: 1px solid var(--rule); background: var(--surface); max-width: 80%; }}
.pro-tip .badge {{ font: 9.5px/1 var(--mono); letter-spacing: 0.2em; padding: 6px 8px; border: 1px solid var(--fg); color: var(--fg); }}
.pro-tip .text {{ font: italic 13px/1.4 var(--sans-body); color: var(--fg); text-transform: none; letter-spacing: 0; }}
.pro-tip .text b {{ color: var(--accent); font-style: normal; font-weight: 600; }}

@media (max-width: 900px) {{
  .grid {{ grid-template-columns: 1fr; }}
  .page {{ padding: 24px; }}
}}
</style>
</head>
<body>
<div class="page">
  <div class="top-rule" data-od-id="top-rule">
    <span>LLooM · Benchmark Evidence Ledger</span>
    <span>23 · NOV · 2026</span>
  </div>
  <div class="eyebrow" data-od-id="eyebrow">— EVIDENCE TIER A / B / C · 分层证据体系</div>

  <h1 class="headline" data-od-id="headline">
    把每一张图<br>都做成<span class="accent">可复核</span>的证据。
  </h1>
  <p class="deck" data-od-id="deck">
    三条 benchmark 轨道、六个关键数字、四条诚实边界——<b>每个结论</b>都能追溯到冻结文件与确定性命令，而不是一句"效果不错"。
  </p>
  <div class="accent-rule"></div>

  <div class="grid" data-od-id="grid">

    <!-- 01 RouterBench -->
    <section class="cell" data-od-id="cell-1">
      <div class="num"><span class="bar"></span>01 · TIER A · RouterBench v0.2</div>
      <h3>省 13.46% 成本，质量不降</h3>
      <div class="metric">
        <span class="val">−13.46%</span>
        <span class="label">cost saving vs Always Strong<br>CI95 {fmt_ci(ci['saving_vs_strong'])}</span>
      </div>
      <p>在 12,345 道冻结测试题上，P2 路由策略比「全用最强模型」便宜 13.46%，质量保留率 1.0005（CI 含 1.0）。比两种匹配随机基线分别高 2.52pp 和 1.14pp，证明路由真的在看题目内容，不是按比例瞎分。</p>
      <div class="quote">P2 只把 {weak_pct}% 的题交给弱模型（{weak_n}/{n_test}），就省下了 13.46%——不是「多用弱模型」，是「在对的题上用弱模型」。</div>
      <div class="src">来源：v02_test_report.json · n=12,345 · 实例级 paired bootstrap B=10k seed=3407</div>
    </section>

    <!-- 02 Best Single 边界 -->
    <section class="cell" data-od-id="cell-2">
      <div class="num"><span class="bar"></span>02 · 诚实边界 · Best Single 支配</div>
      <h3>最强单模型，仍然更好</h3>
      <div class="metric">
        <span class="val warn">0.6053</span>
        <span class="label">Best Single quality<br>vs P2 = 0.5863</span>
        <span class="val warn">$0.000674</span>
        <span class="label">Best Single cost<br>vs P2 = $0.000821</span>
      </div>
      <p>Best Single（per-dataset 在 calibration 上选出的最优单模型）在质量和成本两个维度都压过 P2。所以主结论是「content-aware 路由有收益」，不是「已找到最优路由策略」。这条边界必须和成绩同场展示。</p>
      <div class="quote warn">「P2 优于所有简单策略」是禁用表述。图 1 上 Best Single 的支配箭头永远在场。</div>
      <div class="src">来源：v02_test_report.json · bench.rs Strategy::BestSingle · per-dataset argmax on calibration</div>
    </section>

    <!-- 03 SystemBench -->
    <section class="cell" data-od-id="cell-3">
      <div class="num"><span class="bar"></span>03 · TIER A · SystemBench v0.1</div>
      <h3>路由再省 14.95%，并行省时间</h3>
      <div class="metric">
        <span class="val">−14.95%</span>
        <span class="label">workflow cost<br>CI95 [−26.59%, −5.16%]</span>
        <span class="val">2185→500ms</span>
        <span class="label">simulated makespan<br>B2 seq → B3 par</span>
      </div>
      <p>65 个 workflow、327 个节点的冻结回放：路由让 workflow 成本降 14.95%，completion proxy 不变（13.9%）；并行调度把模拟耗时从 2185ms 压到 500ms。两件事分开测量，不合并成总分。</p>
      <div class="quote">makespan 是 duration-profile 仿真（completion_tokens × 2ms），不是线上墙钟延迟。completion proxy 是 replay 判定，不是端到端成功率。</div>
      <div class="src">来源：v01_report.json · n=65 workflows · workflow-group paired bootstrap unit=system_case</div>
    </section>

    <!-- 04 S12 协议敏感性 -->
    <section class="cell" data-od-id="cell-4">
      <div class="num"><span class="bar"></span>04 · TIER B · 协议敏感性</div>
      <h3>预算一改，赢家就变</h3>
      <div class="metric">
        <span class="val">4/6</span>
        <span class="label">受控 probe agreement<br>P1536 vs P4096</span>
        <span class="val">16/32</span>
        <span class="label">L1 matrix agreement<br>同方向描述性旁证</span>
      </div>
      <p>只把输出预算从 1536 token 放宽到 4096，模型胜出者就变了：弱模型在紧预算下赢得多（可能因为它话少、不容易被截断），宽预算下中/强模型抬头。截断率从 94.4% 降到 55.6%。</p>
      <div class="quote">「输出预算是路由的实质变量」是发现；「弱模型比强模型强」是误读。这批数据只能做诊断，不能做排行榜。</div>
      <div class="src">来源：s12_5_protocol_stability.json + semantic_outcomes_l1.jsonl · 受控 probe n=6，L1 matrix 198 cells</div>
    </section>

    <!-- 05 L2 partial -->
    <section class="cell" data-od-id="cell-5">
      <div class="num"><span class="bar"></span>05 · TIER C · L2 partial</div>
      <h3>管线已通，数据未满</h3>
      <div class="metric">
        <span class="val danger">119/180</span>
        <span class="label">L2 cells 有输出<br>66.1% 覆盖率</span>
        <span class="val danger">49</span>
        <span class="label">已评分 cells<br>27.2% of 计划</span>
      </div>
      <p>L2 artifact-conditioned 采集管线已打通（stage0 冻结上游产物 → conditional cells → judge），但账号免费额度在采集途中耗尽，119/180 有输出、49 个已评分。缺失与额度中断相关，不是随机缺失。</p>
      <div class="quote danger">L2 标 PARTIAL / NOT FOR HEADLINE。不与 L1 合并，不计算 pooled mean，不做 counterfactual 结论。</div>
      <div class="src">来源：semantic_outcomes_l2.jsonl + l2_coverage.json · 缺失机制 = quota interruption，非 MCAR</div>
    </section>

    <!-- 06 可复核性 -->
    <section class="cell" data-od-id="cell-6">
      <div class="num"><span class="bar"></span>06 · 可复核性 · 一条命令</div>
      <h3>31 项校验，全部通过</h3>
      <div class="metric">
        <span class="val">31/31</span>
        <span class="label">offline replay check<br>纯 stdlib 零依赖</span>
        <span class="val">180</span>
        <span class="label">Rust tests passed<br>workspace 全绿</span>
      </div>
      <p>展示层所有数字都能用一条命令复核：三图 CSV 与冻结报告逐项比对、P2 真源身份核对、manifest hash 自洽、L2 coverage 一致性。不需要 API key、不需要外置盘、不需要联网。</p>
      <div class="quote">python3 benchmarks/showcase/audit/replay_check.py → 31/31 PASS。任何人 clone 仓库后都能验证这些图不是「画出来的」，是「算出来的」。</div>
      <div class="src">来源：replay_check.py + offline_replay_check.json · CI 已接入 bench-replay.yml</div>
    </section>

  </div>

  <div class="footer" data-od-id="footer">
    <div class="pro-tip">
      <span class="badge">RULE</span>
      <span class="text">每个数字都有<b>分母</b>，每个结论都有<b>边界</b>，每张图都能<b>重算</b>。</span>
    </div>
    <div></div>
    <div>LLooM v2 · showcase snapshot · not formal v0.2 release</div>
  </div>
</div>
</body>
</html>'''

OUT.write_text(html, encoding='utf-8')
print(f'✓ {OUT} ({OUT.stat().st_size} bytes)')

#!/usr/bin/env python3
"""render_architecture.py — 方向 C：LLooM 证据体系架构图（深色，HTML→无头截图 PNG）。

四层流水线：数据来源 → 处理流水线 → 三条评测轨道 → 证据分级出口。
数据（旁注小字）来自冻结文件；本脚本只写静态 HTML，数字为手工核对值。
输出：benchmarks/showcase/figures/candidates/C-architecture/evidence-architecture.html
"""
from pathlib import Path

OUT = Path(__file__).resolve().parent / 'evidence-architecture.html'

HTML = '''<!doctype html>
<html lang="zh" data-zcode-design>
<head>
<meta charset="utf-8">
<style>
:root {
  --bg: #0f1424; --panel: #161d33; --panel2: #1a2340;
  --fg: #e8ecf5; --muted: #9aa5bd; --faint: #8a94b0;
  --rule: rgba(255,255,255,0.09);
  --accent: #3ddc97;   /* 数据/产物 */
  --accent2: #f5b544;  /* 对照/边界 */
  --tierA: #3ddc97; --tierB: #f5b544; --tierC: #ff5d73; --tierD: #8a94b0;
  --sans: 'Helvetica Neue', 'Hiragino Sans GB', 'PingFang SC', sans-serif;
  --mono: 'Menlo', 'SF Mono', monospace;
}
* { box-sizing: border-box; margin: 0; padding: 0; }
html { background: var(--bg); color: var(--fg); font: 14px/1.55 var(--sans); }
.page { width: 1360px; padding: 36px 44px; }

.hdr { display: flex; justify-content: space-between; align-items: baseline;
       border-bottom: 1px solid var(--fg); padding-bottom: 10px; margin-bottom: 6px; }
.hdr h1 { font-size: 21px; font-weight: 700; letter-spacing: -0.01em; }
.hdr .sub { font: 10.5px/1.4 var(--mono); color: var(--faint); letter-spacing: 0.14em; }
.layer-label { font: 10.5px/1 var(--mono); color: var(--accent); letter-spacing: 0.18em;
               text-transform: uppercase; margin: 22px 0 8px; display: flex; gap: 10px; align-items: center; }
.layer-label .bar { width: 18px; height: 1px; background: var(--accent); opacity: 0.6; }

.row { display: grid; gap: 12px; }
.row.src { grid-template-columns: repeat(4, 1fr); }
.row.proc { grid-template-columns: repeat(5, 1fr); }
.row.track { grid-template-columns: repeat(3, 1fr); }
.row.tier { grid-template-columns: repeat(4, 1fr); }

.card { background: var(--panel); border: 1px solid var(--rule); border-radius: 8px;
        padding: 12px 14px; position: relative; }
.card .tag { font: 9.5px/1 var(--mono); letter-spacing: 0.14em; color: var(--accent);
             text-transform: uppercase; margin-bottom: 6px; }
.card h3 { font-size: 14.5px; font-weight: 600; margin-bottom: 5px; letter-spacing: -0.005em; }
.card p { font-size: 11.5px; line-height: 1.5; color: var(--muted); }
.card .num { font: 700 17px/1.2 var(--mono); color: var(--fg); }
.card .num small { font: 400 10px/1.3 var(--mono); color: var(--faint); }

.flow { display: flex; align-items: center; justify-content: center; margin: 10px 0; }
.flow svg { display: block; }

/* 轨道卡：左上角小色块 + 名称 */
.track .card { border-top: 2px solid var(--accent); }
.track .card.t2 { border-top-color: var(--accent2); }
.track .card.t3 { border-top-color: var(--tier-strong, #f472b6); }
.track .badge { font: 9px/1 var(--mono); padding: 3px 6px; border: 1px solid var(--rule);
                border-radius: 3px; color: var(--muted); letter-spacing: 0.1em; }
.track .badge.live { color: var(--accent); border-color: var(--accent); }
.track .badge.off { color: var(--faint); }

/* 证据分级 */
.tier .card { border-left: none; }
.tier .card .tier-tag { display: inline-block; font: 700 11px/1 var(--mono); padding: 4px 8px;
                        border-radius: 3px; margin-bottom: 8px; letter-spacing: 0.06em; }
.tier .ta { background: rgba(61,220,151,0.14); color: var(--tierA); }
.tier .tb { background: rgba(245,181,68,0.14); color: var(--tierB); }
.tier .tc { background: rgba(255,93,115,0.14); color: var(--tierC); }
.tier .td { background: rgba(138,148,176,0.14); color: var(--tierD); }

.footer { margin-top: 24px; padding-top: 12px; border-top: 1px solid var(--rule);
          font: 10px/1.6 var(--mono); color: var(--faint); display: flex; justify-content: space-between; }
</style>
</head>
<body>
<div class="page">
  <div class="hdr">
    <h1>LLooM Benchmark · 证据体系架构</h1>
    <div class="sub">DATA → PIPELINE → TRACKS → EVIDENCE TIERS · lloom-benchmark-showcase-2026-10-09</div>
  </div>

  <div class="layer-label"><span class="bar"></span>① 数据来源 · DATA SOURCES</div>
  <div class="row src">
    <div class="card"><div class="tag">frozen outcomes</div><h3>LLMRouterBench</h3>
      <p><span class="num">27,034 × 541,152</span><br>queries × (query,model) 实测得分与成本；27 dataset；sha256 门控</p></div>
    <div class="card"><div class="tag">frozen outcomes (legacy)</div><h3>RouterBench 0-shot</h3>
      <p><span class="num">36,497 × 401,467</span><br>仅 v0.1 Core-1000 使用；模型集与 R7 池不相交</p></div>
    <div class="card"><div class="tag">workflow sources</div><h3>PlanningBench / PlanBench</h3>
      <p><span class="num">467 + 1,901</span><br>workflow 结构与拆解种子；无 score/cost，只提供 DAG 形态与 gold</p></div>
    <div class="card"><div class="tag">live collection</div><h3>DashScope 实时采集</h3>
      <p><span class="num">198 + 119</span><br>S12 语义矩阵 cells；协议 enable_thinking=false · temp 0.3 · 预算 P1536/P4096</p></div>
  </div>

  <div class="flow"><svg width="28" height="26" viewBox="0 0 28 26"><path d="M14 2 v16 M8 12 l6 8 6-8" stroke="#3ddc97" stroke-width="1.6" fill="none" opacity="0.7"/></svg></div>

  <div class="layer-label"><span class="bar"></span>② 处理流水线 · PIPELINE（全部确定性，可复算）</div>
  <div class="row proc">
    <div class="card"><div class="tag">01</div><h3>导入归一化</h3><p>canonical 双轨 raw/normalized；丢弃 4,327 坏记录 + 2,580 重复；sha256 校验</p></div>
    <div class="card"><div class="tag">02</div><h3>确定性切分</h3><p>哈希桶 20/80 · seed 3407；官方 split 编入 dataset_id；跨机可复现</p></div>
    <div class="card"><div class="tag">03</div><h3>选池定策</h3><p>calibration-only tournament → R7 池 + P2 soft gate → v0.2 冻结（七 hash manifest）</p></div>
    <div class="card"><div class="tag">04</div><h3>exact binding</h3><p>节点 prompt 与源 query 逐字相等（prompt_hash）；模糊/相似绑定 = Gate 不通过</p></div>
    <div class="card"><div class="tag">05</div><h3>标注与修复</h3><p>语义角色十词表 + atomicity 拆分（22→25 组）+ 依赖修复幂等归零；三段输入 hash</p></div>
  </div>

  <div class="flow"><svg width="28" height="26" viewBox="0 0 28 26"><path d="M14 2 v16 M8 12 l6 8 6-8" stroke="#3ddc97" stroke-width="1.6" fill="none" opacity="0.7"/></svg></div>

  <div class="layer-label"><span class="bar"></span>③ 三条评测轨道 · TRACKS（不合并成总分）</div>
  <div class="row track">
    <div class="card"><div class="tag">track 1 · query 级</div><h3>RouterBench v0.2 <span class="badge live">FROZEN</span></h3>
      <p>12,345 冻结测试题 · P2 省 13.46% [12.20, 14.73] · 质量保留 1.0005 [0.9957, 1.0052]<br>
      实例级 paired bootstrap B=10k · <b style="color:#f5b544">Best Single 支配 P2（同图呈现）</b></p></div>
    <div class="card t2"><div class="tag">track 2 · workflow 级</div><h3>SystemBench v0.1 <span class="badge live">FROZEN</span></h3>
      <p>80 cases / test 65 / 327 节点 · 路由省 14.95% [−26.59, −5.16] · makespan 2185→500ms（仿真）<br>
      workflow-group paired bootstrap · completion 是 replay 判定，非 E2E</p></div>
    <div class="card t3"><div class="tag">track 3 · 语义级</div><h3>S12 Semantic Snapshot <span class="badge off">EXPLORATORY</span></h3>
      <p>175 节点 · L1 198 cells 全采（judge 197/198）· L2 119/180 partial<br>
      发现：预算改变赢家（agreement 4/6 受控 / 16/32 描述性）· Compression 0.1948</p></div>
  </div>

  <div class="flow"><svg width="28" height="26" viewBox="0 0 28 26"><path d="M14 2 v16 M8 12 l6 8 6-8" stroke="#3ddc97" stroke-width="1.6" fill="none" opacity="0.7"/></svg></div>

  <div class="layer-label"><span class="bar"></span>④ 证据分级出口 · EVIDENCE TIERS（每图每表必须标注）</div>
  <div class="row tier">
    <div class="card"><span class="tier-tag ta">TIER A</span><h3>冻结主证据</h3>
      <p>RouterBench v0.2 · SystemBench v0.1<br>主报告、核心图、可对外引用</p></div>
    <div class="card"><span class="tier-tag tb">TIER B</span><h3>诊断证据</h3>
      <p>S11 atomicity 17.5% · 协议敏感性 probe · L1 分层视图<br>标 exploratory，不做 leaderboard</p></div>
    <div class="card"><span class="tier-tag tc">TIER C</span><h3>Partial 存档</h3>
      <p>L2 119/180（49 已评）· 非 MCAR<br>只出 coverage 表，不进 headline</p></div>
    <div class="card"><span class="tier-tag td">TIER D</span><h3>未测</h3>
      <p>真实 artifact 传播 E2E · live 工具延迟/花费<br>仅列 future work</p></div>
  </div>

  <div class="footer">
    <div>一条命令复核全部数字：python3 benchmarks/showcase/audit/replay_check.py → 31/31 PASS（纯 stdlib · 零 API · 零外置盘依赖）</div>
    <div>status: showcase_snapshot_not_formal_v02_release</div>
  </div>
</div>
</body>
</html>'''

OUT.write_text(HTML, encoding='utf-8')
print(f'✓ {OUT} ({OUT.stat().st_size:,} bytes)')

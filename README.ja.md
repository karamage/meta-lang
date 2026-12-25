<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.svg">
    <img alt="meta-lang — 形式検証・コード紐付けアーキテクチャ・設計判断(ADR)・品質ゲート" src="docs/assets/hero-light.svg" width="100%">
  </picture>
</p>

<p align="center">
  <b>仕様に書いたルールを検証し、同じルールで実データを判定する。</b>
</p>

<p align="center">
  <a href="https://karamage.github.io/meta-lang-ide/"><b>ブラウザの IDE で試す ↗</b></a>
</p>

<p align="center">
  <a href="https://github.com/karamage/meta-lang/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/karamage/meta-lang/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.88%2B-orange">
  <img alt="License" src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue">
  <a href="README.md"><img alt="English" src="https://img.shields.io/badge/README-English-blue"></a>
</p>

<p align="center">
  <a href="#ライブ-workbench">ライブ Workbench</a> ·
  <a href="#agentsmd--claudemd-を超えるハーネスエンジニアリング">AGENTS.md &amp; ハーネス</a> ·
  <a href="#アーキテクチャと形式証明を-1-ファイルに">アーキテクチャ＋証明</a> ·
  <a href="#1-ファイルで-2-種類のバグを捕まえる">モデル検査＆適合テスト</a> ·
  <a href="#エージェント開発ループ">エージェント運用</a> ·
  <a href="#meta-lang-ide-ブラウザで仕様を書く">IDE</a> ·
  <a href="#spec-studio-meta-仕様のライブエディタ">Spec Studio</a> ·
  <a href="#他ツールとの比較">比較</a> ·
  <a href="https://karamage.github.io/meta-lang/ja/">入門ガイド</a>
</p>

## 仕様をそのまま Quality Gate にする

本番リリースには承認が 2 件必要。緊急修正なら 1 件でよい。では、緊急修正の承認数を誤って 0 件にしたらどうなるか。

[リリース仕様](examples/release/gate.meta)では、必要な承認数を決定表に一度だけ書きます。`law` で「本番では必ず 1 件以上の承認が必要」と検証し、同じ決定表を使って [JSON レポート](examples/release/report.json) の全件を判定します。専用のテストスクリプトは不要です。

```meta
law NoBypass {
  forall h in Bool: required(Production, h) >= 1
}

json "report.json" at "/deployments" each d: Deployment {
  ensure d.testsPassed
  ensure d.approvals >= required(d.stage, d.hotfix)
}
```

Rust 1.88 以降で、リポジトリ直下から試せます。

```sh
cargo run -- verify examples/release/gate.meta
cargo run -- compile examples/release/gate.meta --emit plan
cargo run -- check examples/release/gate.meta --format agent
```

手元に環境がなくても、[ブラウザの IDE でこの仕様を開き](https://karamage.github.io/meta-lang-ide/?gh=karamage/meta-lang/examples/release/gate.meta)、本番の緊急修正に必要な承認数を 0 に変えて試せます。

| 試すこと | 判定 | 終了コード |
|---|---|---|
| 配布時のレポートで実行する | 合格 | `0` |
| レポートの 2 件目の承認数を 1 に減らす | `report.json#/deployments/1` と違反した仕様行を表示 | `1` |
| 決定表で本番の緊急修正に必要な承認数を 0 にする | コンパイル時に反例 `h = true` を表示 | `2` |

この例の [`proof exhaustive`](docs/language.md#proof-policy) は、サンプリングに留まった検証結果を拒否します。データの型と判定式は[型付き JSON 契約](docs/language.md#typed-json-contracts)で定義できます。

<a id="ライブ-workbench"></a>

---

<p align="center"><b>インストール不要・ブラウザで動くライブ Workbench</b></p>

<div align="center">
<table>
  <tr>
    <td align="center" width="33%">
      <h3><a href="https://karamage.github.io/meta-lang/workbench.html">meta-lang 自身 ↗</a></h3>
      <a href="gate.meta">gate.meta</a> · 15コンポーネント・4 ADR・公開シンボル99%カバー
    </td>
    <td align="center" width="33%">
      <h3><a href="https://karamage.github.io/meta-lang/workbench-redis.html">Redis Reactor ↗</a></h3>
      <a href="examples/architecture/redis_reactor.meta">仕様</a> · C境界＋ADR＋バリアLTL証明
    </td>
    <td align="center" width="33%">
      <h3><a href="https://karamage.github.io/meta-lang/workbench-escrow.html">Escrow Service ↗</a></h3>
      <a href="examples/escrow/escrow.meta">仕様</a> · 状態機械ステッパー＋手数料表＋MBT
    </td>
  </tr>
</table>
</div>

<p align="center">
  <a href="https://karamage.github.io/meta-lang/workbench.html">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/assets/workbench-dark.svg">
      <source media="(prefers-color-scheme: light)" srcset="docs/assets/workbench-light.svg">
      <img alt="meta-lang Workbench：システムアーキテクチャマップ、禁止境界、ADRと却下済み代替案インスペクタ、形式状態機械証明" src="docs/assets/workbench-light.svg" width="100%">
    </picture>
  </a>
</p>

---

## `AGENTS.md` / `CLAUDE.md` を超えるハーネスエンジニアリング

**`AGENTS.md`** や **`CLAUDE.md`**、`.cursorrules` といった自然言語の指示書は導入しやすい一方、それだけでは堅牢な **AI コーディングエージェント用ハーネス（検証ハーネス）** として機能しきれません。

| 自然言語の `AGENTS.md` / `CLAUDE.md` の限界 | `meta-lang` ハーネスによる解決 |
|---|---|
| **自然言語はビルドを落とせない**（コンテキストが長くなると無視される） | `meta check` が `gate.meta` を決定論的な CI ＆ `Stop` フックの終了ゲート（`0`/`1`/`2`）として強制。 |
| **コード変更でドキュメントが静かに陳腐化する** | `meta reconcile` が宣言境界と実インポート・Git 共変更を突合し、`lock symbol` / `@meta-label` が `meta.lock` で実装を固定。 |
| **肥大化した `AGENTS.md` がトークンを浪費する** | `meta contract <file>` が編集対象ファイルに関係する境界・ロック・ADR だけをピンポイント出力。 |
| **セッションを跨ぐと却下済みの案をエージェントが再提案する** | `adr` に `rationale` と `reject`（却下済み代替案）を記録し、違反時に再提案禁止を明示。 |
| **テストを通すためにエージェントがテスト側を改ざんする** | `protect`＋SHA-256 `meta.lock`＋`PreToolUse` ガード（`claude-guard`）で物差し自体を保護。 |
| **仕様そのものの抜け漏れ・競合に気づけない** | `meta verify` が実装前に決定表・並行競合・デッドロック・LTL 活性・Markov SLA を形式証明。 |
| **セッションごとにエージェントがコードベースを読み直す** | **Cognition Index**（`meta.index`）がファイルごとにエージェント自身が書いた 1 行を保持し、ソースのハッシュに束縛。ファイルを編集すると、読み直して書き直すまでその行は stale となりゲートが落ちる。**MCP**（`meta mcp`）でも配信。 |

**`AGENTS.md`** には「編集前に `meta contract <file>`、編集後に `meta check --format agent` を実行する」という最小限の導線だけを書き、実際のルール強制と検証は `meta-lang` の**決定論的ハーネス**に任せる構成が最適です。

---

## Cognition Index: エージェントが毎回忘れる「システムの理解」を、ゲートで正しく保つ

コーディングエージェントは新しいセッションのたびに同じファイルを読み直し、各ファイルの役割を調べ直します。`meta.index` はその理解を一度だけ書き残す仕組みです。**ファイルごとに 1 行**、エージェントが実際のソースから書き、Git でバージョン管理し、毎セッションの最初に読みます。以下は meta-lang 自身のインデックスです（84 ファイル・44,143 行の Rust を約 6,200 トークンで記述、**圧縮率 63 倍**）。

```text
== src/engine/ ==
mod.rs [AQ9L] @a7e7debd9cd5 F: Executes a Gate in ruler, static and exec phases and assembles the Report with governing ADRs and hints | R: src/ir.rs, src/lock.rs, src/engine/arch.rs, src/report/mod.rs | A: run, Report, CheckReport, Options, Status, Finding | S: A tampered ruler skips exec checks; results are reported in spec order even though static checks run in parallel; findings are capped at 50 per check; run is a locked symbol
```

**F** はファイルの責務、**R** は安全に変更するために一緒に読むべきファイル、**A** は呼び出し側が依存する API、**S** はコードから推測できないが壊してはいけない制約です。`[AQ9L]` はレイヤー・ドメイン・重要度・規模、`@a7e7debd9cd5` は記述対象ソースの SHA-256 です。

自然言語の要約は気づかないうちに古くなりますが、この行は meta-lang がコードと同じように検査します。

| ドリフト | 検出条件 | エージェントへの指示 |
|---|---|---|
| **stale** | 行を書いた後にファイルが変更された | 読み直して行を書き直す（根拠は `meta index plan` が出力） |
| **missing** | 対象範囲のファイルに行がない | 行を書く |
| **invalid** | ファイル内で宣言も使用もされていない `A` の名前、存在しない `R` のパス、辞書にないタグ、上限超過の `S` | エントリを直す。**存在しない API はインデックスに入らない** |
| **orphan** | ファイルが削除された | `meta index rm` |

`gate.meta` に 1 行足すだけで有効になります。Claude Code の Stop フックが、コードの理解が最新になるまでエージェントの作業を続けさせます。

```meta
req COGNITION "Every Rust source file has a fresh, grounded Cognition Index entry" {
  files "src/**/*.rs" must be indexed
}
```

```sh
meta index plan                      # 根拠つき作業キュー（source_sha・公開シンボル・import・被 import・現在の行）
meta index set src/store.rs --sha 72f80334d3de --tags PM8 --f "..." --a Store,open --s "..."
meta index impact src/store.rs       # R で参照しているファイル・import 元・利用コンポーネント
meta mcp install claude-code         # MCP サーバーを .mcp.json に登録（cursor / vscode / codex も可）
```

書き込みは全件成功か全件失敗のどちらかで、読んだソースのハッシュとインデックスファイル自体の両方に対する compare-and-swap、一時ファイルからの rename による原子的な置き換えで行います。`meta contract <file>` はそのファイルの行と依存元を表示し、`meta map` と SessionStart フックはインデックス全体を配信します（大きい場合はカーソル付きで分割）。Workbench には絞り込み可能な **Cognition Index** ビューがあります。

`meta mcp` は stdio で 19 個のツール（`meta_map`・`meta_contract`・`meta_check`・`meta_verify`・`meta_mutate`・`meta_linearize`・`meta_sim`・`meta_trace`・`meta_inspect`・`meta_reconcile`・`meta_scan`・`meta_diff`・`meta_history`・`meta_index_overview` / `_plan` / `_update` / `_search` / `_impact` / `_status`）を公開します。すべてのツールは同じ `meta` バイナリを実行するので、`meta_check` の判定は CI や Stop フックの判定と一致します。

Cognition Index は [AOCI-CODE](https://github.com/aoci-spec/aoci-code) のファイル単位 FRAS の考え方を、meta-lang の決定論的ゲートに合わせて取り込んだものです。AOCI はモデルが書いたマップを MCP ワークフローで管理し、データベーススキーマも索引化します。meta-lang はシンボルとパスによる裏付け検査と 1 行のゲートを加え、各行を仕様内のコンポーネント・ADR・コントラクトと結び付けます。

---

## なぜ `meta-lang` なのか

既存ツールの多くは問題の片側しか解決しません。

- **形式モデル検査器**（TLA+、Alloy、FizzBee）はプロトコルを単体で証明できますが、コードベースのモジュール境界や設計判断（ADR）、API シグネチャの改変防止、テスト改ざん防止までは扱えません。
- **アーキテクチャ／ドキュメント検証ツール**（AEL、ArchUnit、各種リンタ）は静的な依存境界を検査できますが、状態機械や並行競合、活性（Liveness）を形式証明したり、実装をモデルに対して適合テストしたりはできません。

**`meta-lang` はその両方を、外部ランタイム不要の単一 Rust バイナリに統合します。**

- **ミリ秒単位の形式証明（`meta verify`）:** 決定表の網羅性・無矛盾性、並行状態機械のレース・デッドロック・クラッシュ復旧（`ephemeral`）、完全 LTL＋CTL `possibly`、`N!` 対称性削減、正確な Markov 連鎖の確率・p95/p99 レイテンシ SLA を単体で検証します。
- **コードに紐づくアーキテクチャと設計判断（`component` / `adr` / `layers` / `waive`）:** Rust、TypeScript/JS、Python、Go、C/C++、Java、Kotlin のインポートから禁止境界を機械検査します。違反時には根拠となる **`adr`** の理由と**却下済み代替案（`reject`）**を提示し、エージェントが却下済みの案を再提案するのを防ぎます。
- **編集前コントラクトと実態突合（`meta contract` / `meta reconcile` / `meta scan`）:** エージェントはファイル編集前に `meta contract <file>` を実行し、禁止インポート・ロック済みシグネチャ・`@meta-label` 保護区間・関連 ADR を一括取得できます。`meta scan` と `meta reconcile` は、インポートがないのに Git で毎回一緒に変更される**隠れた時間的結合（co-change）**、循環依存、凝集度・不安定度まで可視化します。
- **改ざん不能な物差しとシグネチャロック（`meta.lock`）:** `gate.meta`、受入テスト、フォーマット変更に強い正規化関数シグネチャ（`lock symbol`）、および `// @meta-label <tag>` で囲った重要ロジックを SHA-256 で固定します。
- **ゼロ依存ローカル Workbench（`meta serve`）:** Node や npm ビルド一切なしで、インタラクティブなシステムマップ・状態機械ステッパー・ライブヘルスチェック・編集コントラクト・ADR 一覧・`⌘K` ジャンプパレットを備えた Workbench を `http://127.0.0.1:5273` で即起動できます。

---

## アーキテクチャと形式証明を 1 ファイルに

[`examples/architecture/redis_reactor.meta`](examples/architecture/redis_reactor.meta) では、C 言語の依存境界・ADR（却下済み代替案つき）・関数シグネチャロック・`@meta-label` 保護・I/O スレッドバリアの形式状態機械を **1 つの `.meta` ファイル** にまとめています。

```meta
type Phase = Idle | ReadingIO | ExecutingCmd | WritingIO

spec redis-reactor {
  tier standard

  adr THREADED_IO "Threaded I/O without parallel command execution" {
    statement "Use optional I/O threads only for socket reads and reply writes behind main-loop barriers."
    rationale "Socket syscalls dominate CPU at high connection counts; keeping command execution on the main loop preserves lock-free atomicity."
    reject per_thread_event_loops "Separate loops per thread would require cross-thread command handoff and locks on the client list."
    governs event_loop, networking, BARRIER
  }

  component event_loop "AE Event Loop" {
    owns "src/ae*"
    forbids networking per THREADED_IO reason "The reactor sits strictly below the networking layer."
    lock symbol "aeProcessEvents" in "src/ae.c"
    lock label "reactor-dispatch"
  }

  component networking "Networking & I/O Threads" {
    owns "src/networking.c", "src/connection.*"
    uses event_loop
  }

  req BARRIER "Main loop executes commands atomically while I/O threads are idle" per THREADED_IO {
    machine ReactorBarrier {
      state { phase: Phase, io_threads_busy: Int where self in 0..=2, cmd_running: Bool }
      init  { phase: Idle, io_threads_busy: 0, cmd_running: false }

      invariant LockFreeCommandExecution { cmd_running implies io_threads_busy == 0 }
      property  AlwaysReturnsToIdle      { phase != Idle leads_to phase == Idle }
    }
  }
}
```

エージェントが `src/ae.c` を編集する前に `meta contract --spec examples/architecture/redis_reactor.meta src/ae.c` を実行すると、禁止インポート・ロック状態・ADR の判断理由・却下済み代替案がそのまま返ります。違反したまま `meta check --format agent` を走らせると、該当行・ADR 理由・`Do not re-propose already-rejected alternatives: per_thread_event_loops.` を添えて即時失敗します。

---

## 1 ファイルで 2 種類のバグを捕まえる

[`examples/escrow/escrow.meta`](examples/escrow/escrow.meta) のエスクロー状態機械では、実装を 1 行も動かす前に仕様上の残高オーバーフローを最短 5 ステップの反例で検出し、さらに `bind json` で Python 実装をモデルに対して自動テストして、失敗トレースを最小 3 ステップまで自動縮小（Shrinking）します。

<p align="center"><img src="docs/assets/demo.svg" alt="meta verify による最短反例トレース" width="760"></p>
<p align="center"><img src="docs/assets/conformance.svg" alt="meta check による実装バグ検出と自動縮小" width="860"></p>

```sh
meta verify examples/escrow/escrow.meta
meta check  examples/escrow/escrow.meta
ESCROW_BUG=1 meta check examples/escrow/escrow.meta --save-failure fail.log.json
meta trace  examples/escrow/escrow.meta --validate-log fail.log.json   # 外部プロセスなしでオフライン検査
```

### 仕様そのものは十分か: `meta mutate`

検証に合格しても、確かめたのは誰かが書いた条件だけです。`meta mutate` は仕様のガード・更新・決定表・関数にわざとバグを埋め込み、それでも `meta verify` が通ってしまうものを一覧にします。

このコマンドは、看板にしていたエスクローの例から穴を見つけました。要求のタイトルは「係争中は資金を凍結する」なのに、凍結を確かめる条件がどこにも書かれていませんでした。

```console
$ meta mutate examples/escrow/escrow.meta          # 修正前
SURVIVED Escrow release require  [enum value] examples/escrow/escrow.meta:67
  - Funded
  + Disputed
    after deposit(amount: 100), dispute(), release() reaches { held: 0, status: Released }; the spec does not allow this step
```

`transition DisputeFreezesFunds { ... }` を 1 つ足すと、このバグは検出されます。元の仕様と動作がまったく同じ変異は、状態グラフ全体を比べて見分け、点数に含めません。`--min-score 90` を付ければ、点数をそのままゲートにできます。

### 並行に動いた本物のシステムは仕様どおりか: `meta linearize`

`bind` は呼び出しを 1 つずつ再生しますが、実際のクライアントの呼び出しは重なります。クライアントが見た結果を 1 行 1 呼び出しの JSON で記録すると、`meta linearize` は「1 つずつ順番に実行した」と説明できる並びがあるかを、`machine` を基準に判定します。

```console
$ meta linearize examples/linearizability/shop.meta examples/linearizability/oversold.jsonl
FAIL 7 calls by 5 processes on `Shop`: not linearizable
  no order of the calls explains line 7 (process dan):
    buy() → ok

  with every other returned call explained:
    in { sold: 3, stock: 0 } `require stock > 0` is false, but `buy` was accepted

  ann  buy() → ok, saw { stock: 2 }  ├───┤
  bob  buy() → ok, saw { stock: 1 }    ├───┤
  ann  buy() → ok                            ├───────┤
  bob  buy() → ok                              ├───┤
  eve  refund() → ?                              ├───────────╌
  cat  read { stock: 0 }                               ├─┤
  dan  buy() → ok                                          ├─┤  ◀
```

タイムアウトした呼び出しは、Jepsen と同じく「開始後のどこかで効いたかもしれないし、効かなかったかもしれない」として扱います。[`shop.py`](examples/linearizability/shop.py) は本物のスレッドを、ロックあり・なし（`--broken`）で動かします。探索は Wing と Gong の方法に Lowe のメモ化を加えたもので、ランダムな履歴 4,000 件で総当たりの結果と一致することをテストしています。

### 再現可能な型付きトレース・到達目標の観測・名前付きシナリオ

最短 BFS 到達経路や安全性反例を型付き記録（`meta-trace/v1`）や実験的 ITF（ADR-015）として保存し、CI で厳密再生したり、シミュレーション中に乱数列を変えず到達目標を観測したり、仕様内の `scenario` ブロックとして回帰テストに残せます。

```sh
# Worker::RetriedTwice の最短 4 手を自動抽出し、仕様ハッシュ込みで厳密再生
meta verify examples/concurrency/retries.meta --machine Worker --goal RetriedTwice --trace-out worker.trace.json
meta trace  examples/concurrency/retries.meta --replay worker.trace.json

# 同じ到達目標をシミュレーションで観測し、初到達で停止・保存して再生
meta sim    examples/concurrency/retries.meta --machine Worker --runs 100 --steps 8 --seed 7 \
  --observe RetriedTwice --stop-on-hit --trace-out worker-sim.trace.json
meta trace  examples/concurrency/retries.meta --replay worker-sim.trace.json

# 実験的 ITF 出力、および仕様内 `scenario` 回帰テストの実行
meta verify examples/concurrency/retries.meta --machine Worker --goal RetriedTwice --trace-out worker.itf.json --trace-format itf
meta trace  examples/scenarios/escrow_scenarios.meta --scenario DisputeFreezesFunds
```

並行競合（[`inventory.meta`](examples/concurrency/inventory.meta)）、ロック順序デッドロック（[`transfers.meta`](examples/concurrency/transfers.meta)）、分散クラッシュ復旧と `N!` 対称性削減（[`cache_recovery.meta`](examples/distributed/cache_recovery.meta)）、時間論理の抜け穴検出（[`ticket_loophole.meta`](examples/distributed/ticket_loophole.meta)）、Markov 連鎖のレイテンシ SLA 検証（[`payment_sla.meta`](examples/performance/payment_sla.meta)）もすべて単一バイナリで動作します。Markov の値は根拠付きの区間で判定し、未吸収の確率を捨てて割り直すことはしません。探索が打ち切られたグラフやサンプリングした入力では、`expect` を合格にせず判定不能（`E0544`、終了 2）とします。`meta compile --emit tla|smt2` に `--coverage-out` を付けると変換できた条件・できなかった条件と理由を JSON に書き出し、`--require-complete` で欠落があれば終了 2 にできます。

---

## エージェント開発ループ

| フェーズ | コマンド | 役割 |
|---|---|---|
| **1. 既存コード分析** | `meta scan [--anchors]` | 設定ゼロでリポジトリを解析。モジュール群・循環依存・片方向境界・外部依存・Git 変更ホットスポット・**インポートなしの隠れた共変更（co-change）**、さらにコピペ可能な `--anchors` レシピを抽出。 |
| **2. 初期導入** | `meta setup` | スキャン結果から `gate.meta` を生成し、6 つの Agent Skills（`meta-spec`, `meta-verify`, `meta-debug`, `meta-bind`, `meta-arch`, `meta-index`）を導入、引き継ぎプロンプトを出力。 |
| **3. 全体把握** | `meta map [--mermaid --with-check]` | ソースを読まずにシステム全体のコンポーネント・境界（違反ハイライト付き）・ADR・形式モデル一覧を把握。 |
| **4. 編集前確認** | `meta contract <file>` | 編集対象ファイルの禁止インポート・ロック済みシグネチャ・`@meta-label`・関連 ADR・検証コマンドを表示（`--format ndjson` からのパイプ入力に対応）。 |
| **5. 詳細調査** | `meta inspect <id> --snippets`<br>`meta history <id>` | トークン予算内でエンティティ詳細・ロック済みシンボル抜粋・省略項目一覧を取得、さらに ADR と Git 履歴を確認。 |
| **6. 実態突合** | `meta reconcile` | 宣言した `component` と実際のインポート・Git 共変更を突合し、カバレッジ・逸脱・凝集度・不安定度を報告。 |
| **6½. 理解の更新** | `meta index plan` → `meta index set` | 変更したファイルの Cognition Index の行を書き直す。`must be indexed` でゲートの一部になる。 |
| **7. ゲート実行** | `meta check --format agent [--only-new --strict]`<br>`meta watch [--static-only --ndjson]` | 決定論的ゲート検証（期限切れ waiver 強制・`verified_by` 改ざん検知・`--only-new` 差分フィルタ）またはライブ監視。 |
| **8. レビュー＆可視化** | `meta diff --base origin/main --pr-comment`<br>`meta serve` | 破壊的変更を分類する仕様差分＆PR コメント出力と、Boundary Matrix・ライブ Diff を備えたローカル Workbench UI の起動。 |

```sh
meta hook install claude-code     # SessionStart / PreToolUse (改ざん防止) / PostToolUse (`--only-new`) / Stop (ゲート強制)
meta hook install git-pre-commit  # ステージ済みスナップショットで検証する Git pre-commit フックを導入
meta hook status                  # Claude Code / Git フックの導入状態を確認
meta mcp install claude-code      # 19 ツールの MCP サーバーを登録（.mcp.json。cursor / vscode / codex / all）
meta doctor                       # Git・仕様・meta.lock・waiver 期限・フック・Skills・インデックス・MCP・PATH の健全性診断
meta doc                          # オフライン内蔵リファレンス
```

---

## meta-lang IDE: ブラウザで仕様を書く

[**meta-lang IDE**](https://karamage.github.io/meta-lang-ide/) は、このコンパイラを WebAssembly としてブラウザ内で動かします。インストールは不要で、ファイルがブラウザの外へ送られることもありません。初めて開くと、バグが入った 6 つの小さな仕様を順に直すツアーが始まります。

<p align="center">
  <a href="https://karamage.github.io/meta-lang-ide/"><img src="https://raw.githubusercontent.com/karamage/meta-lang-ide/main/docs/images/demo.gif" alt="meta-lang IDE: デシジョンテーブルの不足行を追加し、反例を再生してバグを直す様子" width="880"></a>
</p>

- **構造でもテキストでも編集**: 表、状態機械、ADR、コンポーネントをフィールドや表として編集できます。ソースと常に同期し、コメントも残ります。
- **反例の再生**: 成り立たなかった性質を状態グラフ上で 1 手ずつ再生し、途中から別の手も試せます。
- **JSON としての仕様**: すべての構文を [`meta-spec/v1`](https://github.com/karamage/meta-lang-ide/blob/main/docs/meta-spec.md) と相互変換できます。JSON Schema があるので、LLM の構造化出力にも使えます。
- **GitHub 上の仕様へのリンク**: `https://karamage.github.io/meta-lang-ide/?gh=owner/repo/path/to/spec.meta` で直接開けます。

仕様に書いたコマンド（`run`、`bind`）は実行しません。実行には `meta check` を使ってください。ソースコードは [karamage/meta-lang-ide](https://github.com/karamage/meta-lang-ide) にあります。

---

## Spec Studio: `.meta` 仕様のライブエディタ

[**cc-harness-studio**](https://github.com/karamage/cc-harness-studio#7-spec-studio--a-live-editor-for-meta-lang-specifications) には、meta-lang の仕様を GUI で書ける **Spec Studio** が入っています。本物の meta-lang コンパイラをプロセス内で動かし、入力のたびに仕様を検証します（一般的な仕様で 1〜5 ms 程度）。

- **キー入力ごとの証明**: デシジョンテーブルの網羅性と排他性、状態機械のモデル検査、`always` / `leads_to` / `reachable` の時相性質を検証し、反例をエディタ上に表示します。
- **スプレッドシート形式のデシジョンテーブル**: グリッドで編集した内容は `meta fmt` 準拠のソースに書き戻されます。抜けているケースは、それを埋める最小の範囲に広げた修正としてワンクリックで追加できます。証明からテストベクタも生成されます。
- **状態空間エクスプローラ**: 検査済みの状態グラフ上でアクションを 1 つずつ実行したり、ランダムウォークや生成済みの適合トレースを再生したりできます。
- **アーキテクチャ・ADR ビュー、Quality Gate、エージェント向け契約**: `component` の境界、`forbids … per ADR` の依存、却下された代替案、各ファイルについてコーディングエージェントが受け取る編集契約を一画面で確認できます。
- **エクスポート**: Markdown、TLA+、SMT-LIB2、エージェント用プロンプト、GitHub Actions、Graphviz、雛形コード（TS/Python/Rust/Go）、Gate IR JSON、単体で動く HTML エクスプローラ。

<p align="center">
  <img src="https://raw.githubusercontent.com/karamage/cc-harness-studio/main/docs/images/spec-tables.png" alt="Spec Studio: グリッドで編集し、網羅性と無矛盾性を証明した meta-lang のデシジョンテーブル" width="880">
</p>

保存時は複数ファイルの差分レビューと自動スナップショットを経由します。Spec Studio は macOS ネイティブアプリまたはローカルの Web Studio として動きます。インストール方法は [cc-harness-studio の README](https://github.com/karamage/cc-harness-studio) を参照してください。

---

## 他ツールとの比較

| | TLA+ / Quint / Alloy | FizzBee | AEL | リンタ＆スクリプト | **meta-lang** |
|---|:-:|:-:|:-:|:-:|:-:|
| 単一静的バイナリ・外部ランタイム不要（JVM / Python / Node なし） | | | 一部（UIにNode） | ✓ | ✓ |
| 決定表の完全性・無矛盾性を証明 | | | | | ✓ |
| 競合・デッドロック・クラッシュ・完全 LTL + `possibly` + `assume` | ✓ | ✓ | | | ✓ |
| 対称性削減 & 正確な Markov 確率・p95/p99 レイテンシ SLA | 一部 | ✓ | | | ✓ |
| 型付きトレース厳密再生（`meta-trace/v1`）・ITF 出力・`sim --observe`・`scenario` テスト・オフラインログ検査 | 一部（Quint） | 一部 | | | ✓ |
| コード紐付け `component`・`adr`（却下済み代替案）・`waive` | | | ✓ | | ✓ |
| `contract`・`scan`・`reconcile`・Git 共変更・`diff --pr-comment` | | | ✓ | | ✓ |
| シグネチャロック・`@meta-label`・改ざん防止 `meta.lock` | | | ✓ | | ✓ |
| 検証済みモデルに対する実コード適合テスト（自動縮小＆雛形生成） | | ✓ | | | ✓ |
| 組み込みローカル Workbench（`serve`）＆静的 HTML 出力 | | | ✓（Node必須） | | ✓（純Rust） |
| Agent Skills・Claude Code / Git フック・LSP・内蔵 `doc` | | ✓ | ✓ | 一部 | ✓ |
| エージェントが書くファイル単位のインデックス（ハッシュ束縛・実シンボルで検証）`meta.index` | | | | | ✓ |
| CLI と同じゲートを共有する MCP サーバー（`meta mcp`） | | | | | ✓ |

---

## インストールとクイックスタート

```sh
# ビルド済みバイナリ（Linux / macOS, x86_64 / arm64）
curl -fsSL https://raw.githubusercontent.com/karamage/meta-lang/main/install.sh | sh

# ソースからビルド（Rust 1.88+）
cargo install --locked --git https://github.com/karamage/meta-lang meta-lang
```

```sh
meta setup                           # リポジトリ解析・gate.meta 生成・Agent Skills 導入
meta verify                          # 型・法則・決定表・状態機械をミリ秒で形式検証
meta reconcile                       # コンポーネント被覆率・逸脱・隠れた共変更を確認
meta index plan                      # meta.index に書くべきファイルと根拠を表示（続けて `meta index set`）
meta mcp install claude-code         # map・contract・check・インデックスを MCP でエージェントに公開
meta check --allow-ruler-changes     # 仕様編集中にゲートを実行
meta lock                            # 仕様・保護ファイル・ロック済みシグネチャ＆ラベルを固定
meta serve                           # ローカル Workbench を http://127.0.0.1:5273 で起動
```

詳しいリファレンスは [docs/language.md](docs/language.md)・[docs/agents.md](docs/agents.md)・[docs/diagnostics.md](docs/diagnostics.md)・[examples/](examples/) を参照するか、`meta doc` を実行してください。

## ライセンス

[MIT](LICENSE-MIT) または [Apache-2.0](LICENSE-APACHE) のデュアルライセンスです。

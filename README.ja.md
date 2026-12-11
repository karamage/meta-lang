<h1 align="center">meta-lang</h1>

<p align="center">
  <b>まず仕様を検査し、次にコードを仕様に従わせる仕様記述言語。</b><br>
  ルールを型、デシジョンテーブル、状態機械で書くと、<code>meta verify</code> が数ミリ秒でモデル検査して最短の反例を出します。<br>
  競合状態、デッドロック、クラッシュ復旧、完全な LTL + <code>possibly</code>、対称性縮約、マルコフ連鎖による確率・レイテンシ SLA まで単一バイナリで検査します。<br>
  <code>meta check</code> は同じモデルに対して実装（言語は問いません）を実際に動かして照合し、<br>
  ファイル全体を CI と AI コーディングエージェントのための Quality Gate にします。
</p>

<p align="center">
  <a href="https://github.com/karamage/meta-lang/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/karamage/meta-lang/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.88%2B-orange">
  <img alt="License" src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue">
  <a href="README.md"><img alt="English" src="https://img.shields.io/badge/README-English-blue"></a>
</p>

<p align="center">はじめての人は <a href="https://karamage.github.io/meta-lang/ja/">meta-lang 入門</a>（実際の出力を見ながら進むチュートリアル）からどうぞ。</p>

<p align="center"><img src="docs/assets/demo.svg" alt="meta verify が5ステップの反例を表示している画面" width="760"></p>

---

## 1つのファイルで2つのバグを捕まえる

[`examples/escrow/escrow.meta`](examples/escrow/escrow.meta) の一部です。エスクロー（決済の預かり）サービスを状態機械として書いています。

```meta
type Status = Open | Funded | Disputed | Released | Refunded
type Cents = Int where self >= 0 and self <= 10_000

machine Escrow {
  state {
    status: Status,
    held: Cents,
  }

  init {
    status: Open,
    held: 0,
  }

  terminal {
    status in [Released, Refunded]
  }

  invariant Conservation {
    status in [Funded, Disputed] iff held > 0
  }

  action deposit(amount: Int where self in [100, 2_500]) {
    require status == Open
    step {
      status = Funded
      held = amount
    }
  }

  action release() {
    require status == Funded
    step {
      status = Released
      held = 0
    }
  }

  // dispute() と refund() は省略
  bind json "python3 escrow.py machine"
}
```

**1つ目のバグは仕様にあります。** 誰かが `top_up(amount)` アクションを追加しました。1回ごとの金額は正しい範囲に収まっていますが、合計額の上限はどこにもありません。`meta verify` は実装を1行も動かさずに到達可能な状態をすべて調べ、残高が `Cents` の範囲を超えるまでの最短経路を数ミリ秒で返します。上のスクリーンショットがその出力で、5ステップの手順と、あふれる代入の位置を示しています。

**2つ目のバグはコードにあります。** 仕様は正しいのに、`escrow.py` は紛争中でも `release()` を通してしまいます。`meta check` は検証済みのモデルからトレースを合成し、小さな JSON プロトコルで実装に流し、各ステップの結果をモデルで判定します。失敗したトレースは6ステップでしたが、原因に必要な3ステップまで縮められています。

<p align="center"><img src="docs/assets/conformance.svg" alt="meta check が失敗トレースを3ステップに縮めた画面" width="860"></p>

同じファイルには手数料のデシジョンテーブル、それに関する法則（law）、ゲート自体の改ざんを防ぐルールも入っています。手元で試せます。

```sh
meta verify examples/escrow/escrow.meta
meta check  examples/escrow/escrow.meta
ESCROW_BUG=1 meta check examples/escrow/escrow.meta    # 2つ目のバグを仕込む
```

## 競合状態、デッドロック、「いつかは必ず」

業務ルールはコードの行と行のあいだでも壊れます。[`examples/concurrency/inventory.meta`](examples/concurrency/inventory.meta) は在庫最後の1個を売る例です。`checkout` はアトミックではありません。商品を確保し、決済サービスを呼び、そのあとで販売を確定します。これを2人の買い物客が同時に実行します。

```meta
fair action checkout() {
  require stock > 0
  step reserve {
    await stock > 0         // バグ: いま在庫を見て、取るのはあと
  }
  step charge {
  }
  step commit {
    stock = stock - 1
    sold = sold + 1
  }
}

verify { threads 2  crashes true }
```

`step` の境目ごとに他のアクションが割り込めるので、`meta verify` は2つの checkout のあらゆるインタリーブを探索します。

```text
error[E0532]: action `checkout` produced `stock = -1`, violating refinement type `Units`
   = note: counterexample trace (shortest path, 6 transition(s)):
             state 0 (init):   { held: 0, sold: 0, stock: 1 }
             step  1:          checkout().reserve
             state 1:          { held: 0, sold: 0, stock: 1 } ‖ checkout() at charge
             step  2:          checkout().reserve
             state 2:          { held: 0, sold: 0, stock: 1 } ‖ 2× checkout() at charge
             ...
             step  6:          checkout().commit
             state 6 (broken): { held: 0, sold: 2, stock: -1 }
```

修正版は `reserve` で商品を取ります。すると次の問題が出てきます。`crashes true` では、checkout が確保した直後にクラッシュすることがあり、商品は棚から消えたままになります。そこで確保を戻す `expire` アクションを足し、「確保された商品は必ず戻る」を活性プロパティとして書きます。

```meta
property HeldUnitsComeBack { held > 0 leads_to held == 0 }

fair action expire() {
  require held > running(checkout)   // 確保されているのに、それを持つ checkout が動いていない
  step { held = held - 1  stock = stock + 1 }
}
```

`expire` から `fair` を外すと、プロパティは無限に続く反例と、その理由付きで失敗します。

```text
error[E0540]: liveness property `HeldUnitsComeBack` of machine `Shop` fails: in this behaviour the trigger holds but the response never follows
   = note: counterexample (an infinite behaviour: 2 step(s), then nothing happens forever):
             state 0 (init):    { held: 0, sold: 0, stock: 1 }
             step  1:           checkout().reserve
             state 1:           { held: 1, sold: 0, stock: 0 } ‖ checkout() at charge
             step  2:           checkout() crashes before `charge`
             state 2 (trigger): { held: 1, sold: 0, stock: 0 }
             ...then it stays in state 2 forever: no fair action is enabled there
   = help: `expire` could leave the loop but is not `fair`, so the scheduler may ignore it forever; write `fair action` if the system must eventually take it
```

デッドロックでは、互いを待っているステップを名指しします（[`transfers.meta`](examples/concurrency/transfers.meta)）。

```text
error[E0535]: deadlock in machine `Bank` after 2 step(s): 2 running threads can never continue
   = note: transfer(from: A) is blocked at `lock_second` on `await not contains(locked, other(from))`
   = note: transfer(from: B) is blocked at `lock_second` on `await not contains(locked, other(from))`
   = help: threads that wait for each other deadlock; acquire shared resources in one global order, or release before waiting
```

同じファイルは [`inventory.py`](examples/concurrency/inventory.py) にも `bind` されています。`meta check` は各アクションを逐次的に実行したときの振る舞いとして実装を検査します。

## 分散クラッシュ復旧、対称性縮約、時相の抜け道、確率・SLA 検証

現実のシステムはノード障害、時間経過、確率的な失敗でも壊れます。`meta-lang` は単一の Rust バイナリでこれらをすべて検証します。

**永続 vs `ephemeral` なクラッシュ復旧 + `N!` 対称性縮約**（[`examples/distributed/cache_recovery.meta`](examples/distributed/cache_recovery.meta)）:

```meta
symmetric type Node = N1 | N2 | N3            // 厳密な 3! = 6倍の対称性縮約

machine ReplicatedCache {
  state {
    wal: Map<Node, Ver>,                      // クラッシュ後も残る永続ログ
    ephemeral cache: Map<Node, Ver>,          // ノードクラッシュで初期状態に戻る揮発キャッシュ
  }
  invariant RecoveryAlwaysAvailable {
    (exists n in Node: get_or(cache, n, 0) < get_or(wal, n, 0)) implies enabled(recover)
  }
  property AlwaysSyncable {
    always possibly (forall n in Node: get_or(cache, n, 0) == get_or(wal, n, 0))
  }
  property CacheCatchesUp assume { fault commit } {
    eventually always (forall n in Node: get_or(cache, n, 0) == get_or(wal, n, 0))
  }
  verify { threads 2  crashes true }
}
```

**状態不変条件では見抜けない時相の抜け道**（[`examples/distributed/ticket_loophole.meta`](examples/distributed/ticket_loophole.meta)）:
Basic チケットは後から Flex にアップグレードしても返金不可というルールでは、不変条件 `not (tier == Basic and refunded)` は「購入 → アップグレード → 返金」を見逃します。完全な LTL なら即座に捕まえます。

```meta
property BasicNeverRefunded { always (tier == Basic implies always not refunded) }
property RefundOnlyAfterBooking { (not refunded) unless booked }
property FlexCanRefund { always (booked and not non_refundable and not refunded implies possibly refunded) }
```

**離散時間マルコフ連鎖による確率・テールレイテンシ SLA の厳密検証**（[`examples/performance/payment_sla.meta`](examples/performance/payment_sla.meta)）:

```meta
fair action succeed() weight 80 cost latency = 20 { ... }
fault action retry()  weight 20 cost latency = 150, retries = 1 { ... }

expect prob(status == Succeeded) >= 99%
expect cost(latency) <= 60
expect cost(latency, p95) <= 200
expect cost(latency, p99) <= 350
```

```text
  ✓ machine PaymentRetry  7 states, 6 transitions, 1 invariant, 1 liveness property + deadlock freedom proved over the full state space; latency: mean 57.04 (p50 20, p95 170, p99 320); retries: mean 0.24 (p50 0, p95 1, p99 2); 6 quantitative bounds proved
```

## 何を検査するか

**コードを動かす前に、モデルを検査します**（`meta verify`、`meta sim`、`meta trace`）。

- **デシジョンテーブル**が*網羅的*、*無矛盾*、*死んだ行なし*、*型安全*であることを証明します。漏れがあれば `role: Admin, mfa: false` のように反例となる入力そのものを返します。
- **状態機械**を幅優先で探索し、不変条件、事後条件（`ensure`）、`transition` ルール、各ステップ後の篩型、`enabled(action)` の1ステップ先読み、デッドロック、到達しないアクション、`reachable` 目標を検査します。違反はすべて最短トレースで報告します。
- **並行性とクラッシュ復旧**: 複数 `step` を持つアクションはスレッドとしてインタリーブします。`await` でロックや条件待ち、`choose x in xs` で状態依存の非決定選択、`ephemeral` でノードクラッシュ時に初期化する揮発状態、`running(a)` / `at(a.step)` で実行中スレッドを表現できます。
- **完全な LTL + `possibly` + `assume`**: `always`、`eventually`、`until`、`unless`、`leads_to` の任意ネストと CTL の `possibly`（クラッシュなしで到達可能）を Vardi–Wolper Büchi オートマトンと Emerson–Lei 法で検査します。プロパティごとに `assume { fault a, fair b }` で公平性の仮定を上書きできます。
- **対称性縮約**: `symmetric type Node = N1 | N2 | N3` で状態を正規化し最大 `N!` 倍の状態空間を削減します。リテラル参照で対称性が崩れている場合は `W0545` で警告し安全に通常探索へ戻します。
- **確率・パフォーマンス解析**: `weight` と `cost` から厳密な離散時間マルコフ連鎖を解き、`expect prob(...)` と `expect cost(..., p50|p90|p95|p99)` をミリ秒単位で検証します。
- **シミュレーションとガイド付きトレース**: 大規模モデル向けのモンテカルロ実行（`meta sim`）と、差分（`Δ`）表示・`--extend N` 先読み付きシナリオ再生（`meta trace`）を備えます。

結果には強さが明記されます。探索が網羅的だった場合は `proved over the full state space`、上限に達した場合は `checked (bounded: depth 10)` と表示します。証明でないものを証明とは呼びません。詳しくは [`meta verify` が証明すること](docs/language.md#what-meta-verify-proves) を参照してください。

**モデルに対して実装を検査します**（`meta check`）。

- `bind json "cmd"` や `bind cli "cmd {arg}"` で、テーブルや状態機械を任意の言語の実装につなぎます。デシジョンテーブルからは、すべてのしきい値の両側に置いた境界値テストベクトルが作られます。状態機械からは、全アクションと全遷移を通るトレース（不許可のアクションが拒否されるかを遷移の前後で確認するもの）と、シード固定のランダムウォークが作られます。
- 失敗したトレースは最小になるまで縮めます。縮めた候補は毎回実装で再実行するので、報告されるのは推測ではなく実際に再現する失敗です。

**コードベースを検査します**（これも `meta check`）。

- `protect` で「物差し」を宣言します。実装するエージェントが触ってはいけない受け入れテストや設定です。変更は git diff と `meta.lock` の SHA-256 ピンの両方で検出し、物差しが改ざんされていればコマンド検査は実行しません。
- `added lines in "src/**" must not contain ESCAPE_HATCHES` で、新しく追加された `@ts-ignore`、`#[allow]`、`.skip`、漏れた秘密情報などを禁止します。既存の行では失敗しません。
- アーキテクチャ: `files "src/domain/**" must not import "src/infra/**"`、`layers [...]`、`must have acyclic imports`。TypeScript、JavaScript、Python、Rust、Go、Java、Kotlin に対応しています。
- 振る舞い: 期待値付きの `run`、`cases` テーブル、縮小付きのプロパティテスト `forall`。
- 構造化ファイル: `json "package.json" { ".scripts.test" exists }`。

## 他の手段との比較

| | TLA+ / Alloy | FizzBee | プロパティベーステスト | リンター・スクリプト | **meta-lang** |
|---|:-:|:-:|:-:|:-:|:-:|
| 単一の静的バイナリ（JVM / Python / Bazel 不要） | | | | ✓ | ✓ |
| デシジョンテーブルの網羅性・無矛盾性の証明 | | | | | ✓ |
| 競合・デッドロック・クラッシュ・完全 LTL + `possibly` + `assume` | ✓ | ✓ | | | ✓ |
| 対称性縮約とマルコフ連鎖による確率・レイテンシ SLA | 一部 | ✓ | | | ✓ |
| モデルから生成した実装照合テスト（自動縮小 + アダプタ生成） | | ✓ (MBT) | ✓（モデル手書き） | | ✓ (`bind` + scaffold) |
| 物差し保護（`protect` + `meta.lock`）とコードベース検査 | | | | 一部 | ✓ |
| エージェント向けレポート、フック、Agent Skills | | ✓ (skills) | | 一部 | ✓ |

meta-lang は [FizzBee](https://github.com/fizzbee-io/fizzbee) と TLA+ が切り拓いたモデル検査の実用性を、静的型付きの単一 Rust バイナリかつ実行可能な Quality Gate に統合しています。上限のない証明や外部ソルバーが必要なときは、`meta compile --emit tla`（公平性と時相プロパティを含む）と `--emit smt2` でモデルを書き出し、TLC、Apalache、z3、cvc5 に渡せます。活性の検査結果は、公平性とプロパティの 144 通りの組み合わせすべてで TLC と一致します（[`scripts/tlc-crosscheck.py`](scripts/tlc-crosscheck.py)）。

## インストール

```sh
# ビルド済みバイナリ（Linux と macOS、x86_64 と arm64）
curl -fsSL https://raw.githubusercontent.com/karamage/meta-lang/main/install.sh | sh

# ソースから（Rust 1.88 以上）
cargo install --locked --git https://github.com/karamage/meta-lang meta-lang
```

入るのは静的リンクされた `meta` バイナリ1つだけで、ソルバーやランタイムの準備は不要です。`PATH` に `git` が必要で、仕様中のコマンドは `sh` で実行されます。

## クイックスタート

```sh
cd your-repo
meta init                            # Rust / Node / Python / Go を判別して gate.meta を書く
meta verify                          # 形式モデル（型、法則、テーブル、状態機械）を検査
meta check --allow-ruler-changes     # 仕様がまだ未コミットの段階でゲートを実行
meta lock                            # 仕様と保護ファイルをピン留め（人間が行う手順）
git add gate.meta meta.lock && git commit -m "Add quality gate"
meta check                           # 以降、エージェントと CI はこれを実行する
meta init --claude                   # 任意: Claude Code のフックにゲートを組み込む
meta init --skills                   # 任意: AI エージェント用 Skills（Claude Code / Cursor / Gemini CLI）を導入
meta sim examples/escrow/escrow.meta # モンテカルロシミュレーション（カバレッジ付き）
meta trace examples/escrow/escrow.meta --steps "deposit(amount: 100), dispute()" --extend 1
meta compile examples/escrow/escrow.meta --emit html -o explorer.html  # オフライン対話型状態エクスプローラ
meta compile examples/escrow/escrow.meta --emit scaffold-py -o adapter.py  # MBT アダプタ雛形生成
```

仕様は物差しの一部なので、`meta check` は仕様の未コミットの変更を改ざんとして扱います。ゲートを変えたら `meta lock` し直してコミットすれば、また通るようになります。

終了コードは `0`（合格）、`1`（不合格）、`2`（仕様がコンパイルまたは検証を通らない）です。このリポジトリは自分の `meta` バイナリがこの約束を守っているかをデシジョンテーブルで検査しています。[`gate.meta`](gate.meta) を見てください。

## 30秒で作るコードベースのゲート

形式モデルは必須ではありません。コードに関するルールだけでもゲートになります。

```meta
spec checkout {
  tier standard

  // The ruler: agents may read these files but never change them.
  protect "tests/acceptance/**"

  req PAY-001 "Money is integer cents, never floating point" {
    trace "tests/**"                       // some test must mention PAY-001
    files "src/payments/**/*.ts" must not contain /parseFloat|toFixed/
      hint "Use Money.fromCents(); never convert amounts to floats."
  }

  req ARCH-001 "The domain never imports infrastructure" {
    files "src/domain/**" must not import "src/infra/**"
  }

  req CLI-001 "Quotes are computed correctly" {
    cases "node quote.js {cart}" timeout 10s {
      | cart        | stdout | exit |
      | "[]"        | "0"    | 0    |
      | "[1999, 1]" | "2000" | 0    |
      | "[-1]"      | _      | 1    |
    }
  }

  req HYGIENE "The change does not cheat" {
    added lines in "src/**" must not contain ESCAPE_HATCHES   // @ts-ignore, eslint-disable, #[allow(..)], noqa, ...
    added lines in "**" must not contain SECRETS
  }
}
```

`meta check --format agent` は、失敗をエージェントがそのまま作業できる指示に変えます。

```text
[1] ARCH-001 The domain never imports infrastructure
    rule: files "src/domain/**" must not import "src/infra/**"  (gate.meta:14)
    problem: 1 forbidden import
    - src/domain/order.ts:2: imports "../infra/db" (resolves to src/infra/db), crossing the forbidden boundary "src/infra/**"
        | import { db } from '../infra/db'
    fix: Remove this import. Depend on an interface defined on the allowed side of the boundary instead.
```

最後に、守るべきルールが付きます。直すのは実装でありゲートではないこと、保護ファイルに触らないこと、抑制コメントを足したりテストを飛ばしたりしないこと、です。

## コーディングエージェントとの使い方

コーディングエージェントは人がレビューしきれない速さでコードを書きます。「テストを通して」と頼まれたエージェントは、そのほうが楽ならテストのほうを書き換えます。meta-lang はエージェントの作業の*進め方*は縛りません。固定するのは**出口**です。エージェントが編集できず、ループを終える前に必ず通らなければならない、決定的なゴールの検査です。

**AI コーディングエージェント向け Skills。** `meta init --skills` は [Agent Skills](https://agentskills.io) 準拠の4つのスキル（`meta-spec`、`meta-verify`、`meta-debug`、`meta-bind`）を `.claude/skills/` に配置します。Claude Code、Cursor、Gemini CLI、Codex からそのまま使えます。

**Claude Code フック。** `meta init --claude` で2つのフックが入ります。

- `PreToolUse` → `meta hook claude-guard` は、保護ファイルへの編集と、保護ファイルを書き換えるシェルコマンドを、実行前に拒否します。
- `Stop` → `meta hook claude-stop` は、エージェントが作業を終えようとしたときにゲートを実行します。不合格ならエージェント向けレポートを返し、エージェントは作業を続けます。`--max-blocks N` を付けると、N 回失敗したところで人間に制御を戻します。

**任意のエージェントやループ:**

```sh
until meta check --format agent > feedback.txt; do
  your-agent --prompt "$(cat feedback.txt)"
done
```

`meta compile --emit agent-prompt` は、検証済みのモデルを、エージェントが作業前に読める実装の契約書として出力します。

**CI。** プルリクエストごとにベースブランチと比較して検査すれば、コミット済みの改ざんも見つかります。

```yaml
- uses: actions/checkout@v4
  with:
    fetch-depth: 0
- uses: karamage/meta-lang@v0.1.1
  with:
    spec: gate.meta
```

または、どこでも `meta check --format github --base origin/main` を実行できます（コードスキャン用に `--format sarif`、安定したスキーマの `--format json` もあります）。詳しくは [docs/agents.md](docs/agents.md) を参照してください。

## 言語の概要

| 構文 | 意味 |
|---|---|
| `type T = A \| B`、`type R { f: T }`、`Int where self >= 0` | 列挙型、レコード、篩型 |
| `fn f(x: Int) -> Int = ...` | 純粋で全域な関数 |
| `law Name { forall x in T: p }` | 成り立つべき性質 |
| `decision d(a: A, b: B) -> R { \| a \| b \| -> \| r \| ... }` | デシジョンテーブル。網羅性と無矛盾性を証明 |
| `machine M { state, init, terminal, invariant, action { require, step, ensure } }` | 状態機械。モデル検査の対象 |
| `property P { a leads_to b }`、`eventually`、`always eventually`、`eventually always` | 活性。公平性のもとで検査 |
| `fair action`、`strong fair action`、`fault action` | スケジューラが必ず実行すべきもの、有限回しか起きないもの |
| `action a() { var x: T = e  step s1 { ... }  step s2 { await p ... } }` | 非アトミックなアクション。スレッドとして動き、割り込まれ、クラッシュしうる |
| `transition R { x >= old.x }`、`reachable G { p }` | 全ステップで成り立つルール、到達できるべき状態 |
| `bind json "cmd"` / `bind cli "cmd {arg}"` | 実装をテーブルや状態機械と照合 |
| `include "shared.meta"` | 型、関数、法則の共有 |
| `spec name { tier ...; base ...; protect ... }` | 1ファイル1ゲート。厳しさ、比較基準、物差し |
| `req ID "title" { ... }` | 要件。モデルと検査を1つの ID にまとめる |
| `file`、`files ... must (not) contain`、`must not import`、`layers`、`must have acyclic imports` | 静的検査 |
| `added lines in G must not contain P` | 差分だけを対象にした禁止 |
| `each "a/{x}.up" requires "a/{x}.down"` | 対になるファイルの規則 |
| `json "file" { ".path" == v }` | 構造化ファイルの検査 |
| `run`、`cases`、`forall` | コマンド、例のテーブル、プロパティテスト |
| `hint "..."`、`advisory` | 修正方法の文言、失敗ではなく警告にする |

リファレンス: [docs/language.md](docs/language.md)。診断: [docs/diagnostics.md](docs/diagnostics.md)。例: [examples/](examples/)。

## ツール

- `meta sim` は大規模状態空間でのモンテカルロ実行とカバレッジ計測、`meta trace --steps "..." --extend N` は差分（`Δ`）表示と `N` ステップ先読み付きのガイド実行を行います。
- `meta fmt` は仕様を正規の形に整形します（テーブルは揃え、コメントは残します）。
- `meta lsp` は組み込みの言語サーバーです。入力中の診断（反例付き）、ホバー、ドキュメントシンボル、整形に対応しています。
- `meta compile --emit` は `html`（依存ゼロ・オフライン動作の対話型状態空間エクスプローラ）、`scaffold-py|ts|go|rust`（型付き MBT アダプタ雛形）、`markdown`（Mermaid 図と真理値表を含む生きたドキュメント）、`tla`、`smt2`、`dot`、`agent-prompt`、`json`、`plan`、`github-actions` を出力します。
- `meta init --skills` で AI コーディングエージェント向け Skills を導入できます。
- [editors/vscode](editors/vscode) にシンタックスハイライトがあります。

## リスクに合わせてゲートを選ぶ

| 作るもの | 壊れたときのコスト | Tier | 典型的なゲート |
|---|---|---|---|
| 使い捨てのプロトタイプ、社内スクリプト | 1分で直せる | `prototype` | ビルドが通る、スモークテスト、秘密情報なし |
| UI や日常のプロダクト開発 | ユーザーが混乱する | `standard` | テスト、lint、境界、抜け道なし |
| 認証、決済、マイグレーション | お金と信頼 | `critical` | 上記すべて、全ルールをテストに紐付け、物差しをロック、モデルを検証 |

Tier はコンパイラが受け付ける内容を変えます。`critical` では、すべての要件に ID と `trace`、すべてのコマンドにタイムアウトが必要で、`protect` と `meta.lock` が必須になり、`advisory` は使えません。

## FAQ

**これは形式検証ですか？** モデルについては、明示された範囲内で形式検証です。デシジョンテーブルは厳密に証明し、状態機械は状態空間が有限で十分小さければ網羅的にモデル検査します。上限付きになった場合は出力にそう書きます。実装については形式検証ではありません。`bind` はモデル駆動の適合性テストです。手書きの例よりずっと強力ですが、テストであることに変わりはありません。

**形式モデルを書かないといけませんか？** いいえ。コードベースのルールだけのゲートもよくあります。ルールが込み入っているところにはデシジョンテーブルを、状態があるところには状態機械を足してください。

**シェルスクリプトではだめですか？** 物差しの保護、diff の解析、タイムアウト、読みやすい失敗表示、テストランナーを作り直すことになり、しかもスクリプトの書き間違いは黙って通ったときに初めて気づきます。meta-lang のコンパイラは、書き間違い、未知の名前、不正な正規表現、矛盾した型を、何かを実行する前に弾きます。

**エージェントが `meta lock` を実行したら？** `claude-guard` が止めます。再ロックは git diff 上で保護ファイルの変更として現れます。CI で `origin/main` と比較していれば、コミット済みの改ざんも見つかります。

**Windows は？** コマンドは `sh` で実行します（`META_SHELL` で変更可能）。Git Bash と WSL で動きます。ネイティブ Windows 対応はロードマップにあります。

## ロードマップ

- 共有できるゲートパッケージ（バージョン付きの `include`）
- `meta lsp` を起動する VS Code 拡張
- `json` に加えて `yaml` と `toml` の検査
- ネイティブ Windows のシェル対応

## コントリビュート

Issue と PR を歓迎します。[CONTRIBUTING.md](CONTRIBUTING.md) を参照してください。すべての変更は、このリポジトリ自身の [`gate.meta`](gate.meta) を実行する `meta check` に通る必要があります。

## ライセンス

[MIT](LICENSE-MIT) または [Apache-2.0](LICENSE-APACHE) のデュアルライセンスです。どちらかを選べます。

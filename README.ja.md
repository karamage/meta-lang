<h1 align="center">meta-lang</h1>

<p align="center">
  <b>まず仕様を検査し、次にコードを仕様に従わせる仕様記述言語。</b><br>
  ルールを型、デシジョンテーブル、状態機械で書くと、<code>meta verify</code> が数ミリ秒でモデル検査して最短の反例を出します。<br>
  競合状態、デッドロック、公平性のもとでの活性（liveness）も検査します。<br>
  <code>meta check</code> は同じモデルに対して実装（言語は問いません）を実際に動かして照合し、<br>
  ファイル全体を CI と AI コーディングエージェントのための Quality Gate にします。
</p>

<p align="center">
  <a href="https://github.com/karamage/meta-lang/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/karamage/meta-lang/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.88%2B-orange">
  <img alt="License" src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue">
  <a href="README.md"><img alt="English" src="https://img.shields.io/badge/README-English-blue"></a>
</p>

<p align="center">はじめての人は <a href="https://karamage.github.io/meta-lang/">meta-lang 入門</a>（実際の出力を見ながら進むチュートリアル）からどうぞ。</p>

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

## 何を検査するか

**コードを動かす前に、モデルを検査します**（`meta verify`）。

- **デシジョンテーブル**が*網羅的*（どの入力もいずれかの行に当たる）で、*矛盾がなく*（重なる行は同じ結果を返す）、*死んだ行*がなく、*型が正しい*ことを証明します。漏れがあれば `role: Admin, mfa: false` のように、どの行にも当たらない入力そのものを返します。
- **状態機械**を幅優先で探索し、不変条件、事後条件（`ensure`。`old.x` で遷移前の値を参照）、`transition` ルール、各ステップ後の篩型、デッドロック、到達しないアクション、`reachable` で書いた到達目標を検査します。違反はすべて `init` からの最短トレースで報告します。
- **並行性**: `step` を複数持つアクションはスレッドとして動き、ステップの合間に他のアクションが割り込みます。`await` でロックや条件待ちを表し、`verify { threads N, crashes true }` でスレッド数の上限とステップ間でのクラッシュを指定します。`running(a)` と `at(a.step)` を使えば、処理中の作業について不変条件を書けます。競合状態、更新の消失、デッドロックはインタリーブされたトレースとして返ります。
- **活性**: `eventually`、`always eventually`、`eventually always`、`leads_to` を使う `property` を、`fair`、`strong fair`、`fault` アクションのもとで検査します（TLA+ と同じ意味論）。違反は「投げ縄」として報告します。最初のトレースと、そのあと永遠に繰り返すループです。
- `forall p in Plan, a in Cents: fee(p, a) <= a` のような**法則**を定義域全体で検査します。デシジョンテーブルは関数として呼べます。
- **篩型**（`Int where self >= 0`）が空でないことを証明します。矛盾した型のせいで他の検査が空振りすることはありません。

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

| | TLA+ / Alloy | プロパティベーステスト | リンター・ゲート用スクリプト | LLM レビュー | **meta-lang** |
|---|:-:|:-:|:-:|:-:|:-:|
| 仕様そのもののバグを反例付きで見つける | ✓ | | | | ✓ |
| 競合状態、デッドロック、公平性のもとでの活性 | ✓ | | | | ✓ |
| 実装をモデルと照合する | | ✓（モデルは手書き） | | | ✓（モデルから生成） |
| 同じ入力なら同じ判定 | ✓ | ✓（シード固定時） | ✓ | | ✓ |
| 検査対象のコードがテストを書き換えられない | | | 自前で作れば | | ✓ `protect` + `meta.lock` |
| コードベースのルール（import、レイヤー、禁止パターン） | | | ✓ | 場合による | ✓ |
| エージェントがそのまま動ける出力（`file:line`、ルール、修正方法） | | 一部 | 一部 | ✓ | ✓ |

meta-lang は TLA+ の代わりではありません。モデルは明示的な状態の有限グラフです（上限付きで探索した場合は出力にそう書きます）。並行性は共有状態の上のスレッドで、メッセージチャネルや分散したロールは扱いません。リファインメント写像や上限のない証明もありません。対象は、テーブルと状態機械（並行なものを含む）で書ける大量の業務ルールで、それをコードのゲートと同じツールで検査します。それ以上が必要なときは、`meta compile --emit tla`（公平性と時相プロパティを含む）と `--emit smt2` でモデルを書き出し、TLC、Apalache、z3、cvc5 に渡せます。活性の検査結果は、公平性とプロパティの 144 通りの組み合わせすべてで TLC と一致します（[`scripts/tlc-crosscheck.py`](scripts/tlc-crosscheck.py)）。並行性と公平性のモデルは [FizzBee](https://github.com/fizzbee-io/fizzbee) と TLA+ を参考にしています。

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

**Claude Code。** `meta init --claude` で2つのフックが入ります。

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
- uses: karamage/meta-lang@v0.1.0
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

- `meta fmt` は仕様を正規の形に整形します（テーブルは揃え、コメントは残します）。
- `meta lsp` は組み込みの言語サーバーです。入力中の診断（反例付き）、ホバー、ドキュメントシンボル、整形に対応しています。
- `meta compile --emit` は `markdown`（Mermaid の状態遷移図と真理値表を含む生きたドキュメント）、`tla`、`smt2`、`dot`（Graphviz 用の探索済み状態グラフ全体）、`agent-prompt`、`json`、`plan`、`github-actions` を出力します。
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

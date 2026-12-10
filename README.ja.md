<h1 align="center">meta-lang</h1>

<p align="center">
  <b>仕様をコンパイルして、そのまま Quality Gate として動かす仕様形式言語</b><br>
  「完了の定義」を一度書けば、エージェントのループでも git フックでも CI でも同じ判定が下ります。<br>
  決定論的で、数秒で返り、AI エージェントがそのまま次の一手に使えるエラーを出します。
</p>

<p align="center">
  <a href="https://github.com/karamage/meta-lang/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/karamage/meta-lang/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.88%2B-orange">
  <img alt="License" src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue">
  <a href="README.md"><img alt="English" src="https://img.shields.io/badge/README-English-blue"></a>
</p>

<p align="center"><img src="docs/assets/demo.svg" alt="meta check の実行結果" width="860"></p>

---

## なぜ作ったのか

コーディングエージェントは、人間がレビューできる速度を超えてコードを書くようになりました。開発のボトルネックは「コードを書くこと」から「仕様を満たしているか検証すること」へ移っています。

ところが、その仕様はたいてい自然言語で書かれています。

> 「金額に浮動小数点を使わない」「ドメイン層はインフラ層に依存しない」「マイグレーションは必ず切り戻せる」

自然言語は機械的に検証できません。結局、判定は AI レビュアーに任せて毎回結果が揺れるか、人間が差分を目で追って見落とすかのどちらかになります。しかも「テストが通るまで直して」と頼まれたエージェントは、実装ではなくテストの期待値を書き換えたり、`@ts-ignore` で型チェックを黙らせたり、落ちるテストに `.skip` を付けたりします。

エージェントを何体もつないだ「ソフトウェアファクトリー」では、この問題は解けません。設計 AI、実装 AI、レビュー AI と途中の手順を固定すると、汎用化すれば中身が空になり、特化すれば想定外のタスクで詰まります。縛るべきは途中の手順ではなく、出口です。

```text
  [入口] 目的に必要なコンテキストだけを選ぶ
    │
    ▼
  [途中] モデルを自由に走らせる（手順は縛らない。想定外にもその場で対応できる）
    │
    ▼
  [出口] Quality Gate（ゴール条件の決定論的な自動検証）
           ├── 不合格：具体的なエラー出力ごと、即座にエージェントへ差し戻す
           └── 合格　：ここで初めてループを抜けて出荷する
```

meta-lang は、この出口に置く関所を書くための仕様形式言語です。`.meta` ファイルが仕様で、コンパイラがそれを Quality Gate に変換します。コンパイルが通れば動き、落ちれば「どこで、何が、どう直すべきか」を返します。

## 30 秒で分かる meta-lang

```meta
spec checkout {
  tier standard

  // 物差し。エージェントは読んでもいいが、書き換えてはいけない
  protect "tests/acceptance/**"

  req PAY-001 "金額は整数の cents で扱い、浮動小数点を使わない" {
    trace "tests/**"                       // PAY-001 に言及するテストが存在すること
    files "src/payments/**/*.ts" must not contain /parseFloat|toFixed/
      hint "Money.fromCents() を使い、金額を float に変換しないこと"
  }

  req ARCH-001 "ドメイン層はインフラ層を import しない" {
    files "src/domain/**" must not import "src/infra/**"
  }

  req CLI-001 "見積もり金額が正しく計算される" {
    cases "node quote.js {cart}" timeout 10s {
      | cart        | stdout | exit |
      | "[]"        | "0"    | 0    |
      | "[1999, 1]" | "2000" | 0    |
      | "[-1]"      | _      | 1    |
    }
  }

  req HYGIENE "抜け道で検査を通さない" {
    added lines in "src/**" must not contain ESCAPE_HATCHES   // @ts-ignore, eslint-disable, #[allow(..)], noqa など
    added lines in "**" must not contain SECRETS
  }
}
```

`meta check --format agent` を実行すると、エージェントには次のようなテキストが返ります。そのまま次のプロンプトとして渡せる形式です。

```text
QUALITY GATE FAILED: 4 of 8 checks failed [spec gate.meta, tier standard, base HEAD]

[1] PAY-001 金額は整数の cents で扱い、浮動小数点を使わない
    rule: files "src/payments/**/*.ts" must not contain /parseFloat|toFixed/  (gate.meta:7)
    problem: 1 forbidden match in 1 file
    - src/payments/cart.ts:2:32: matches /parseFloat|toFixed/
        | amounts.reduce((a, b) => a + parseFloat(b), 0)
    fix: Money.fromCents() を使い、金額を float に変換しないこと

[3] CLI-001 見積もり金額が正しく計算される
    rule: cases "node quote.js {cart}" (3 rows)  (gate.meta:16)
    problem: 2 of 3 cases failed
    - gate.meta:18: case cart="[]": expected stdout to equal "0", got "0.00"
    - gate.meta:19: case cart="[1999, 1]": expected stdout to equal "2000", got "2000.00"
    ...

RULES: Fix the implementation, not the gate. Do not modify protected files (...).
```

どの指摘にも場所と、破ったルールと、直し方が付いています。2 体目の AI に採点させないので、同じ入力なら何度動かしても同じ判定になります。

## 何が違うのか

| | AI レビュアー | 手書きのゲートスクリプト | meta-lang |
|---|---|---|---|
| 同じ入力に同じ判定 | ✗ | ✓ | ✓ |
| 仕様の書き間違いを実行前に検出 | 対象外 | ✗（実行時に落ちるか、黙って通る） | ✓ 正規表現・glob・テンプレートを全部コンパイル時に検証 |
| エージェントが物差しを書き換えられない | ✗ | 書くのを忘れなければ | ✓ `protect` と `meta.lock` と git diff が言語に組み込み |
| エージェントが読んで直せる出力 | 場合による | まれ | ✓ `file:line`、ルール、直し方 |
| 振る舞いの仕様 | ✗ | その場しのぎ | ✓ 例示テーブルと、縮小付きのプロパティテスト |
| アーキテクチャのルール | ✗ | 正規表現の山 | ✓ 言語を理解した `must not import` |
| リスクに応じた厳しさ | ✗ | ✗ | ✓ tier によってコンパイラが受け入れる仕様自体が変わる |

## 主な機能

ただの設定ファイルではなくコンパイラです。typo、壊れた正規表現、不正な glob、存在しないプレースホルダ、ID の付け忘れは、rustc 風の診断と「もしかして」の候補付きでコンパイルエラーになります。壊れたゲートが黙って通ることはありません。

物差しの改ざんを言語レベルで防ぎます。`protect` で指定したファイル（受け入れテスト、リンター設定など）と、仕様ファイル自身、`meta.lock` は常に保護対象です。変更は git diff と SHA-256 のピン留めの両方で検出し、改ざんがあった場合はコマンド系の検査をスキップします。改ざんされた物差しで測った結果は信用できないからです。

差分だけを見る検査で抜け道を塞ぎます。`added lines in "src/**" must not contain ESCAPE_HATCHES` は今回の変更で追加された行だけを見るので、既存コードに 400 個ある `@ts-ignore` で落ちることなく、新しい 1 個を確実に止められます。組み込みパターンは `ESCAPE_HATCHES`、`TEST_SKIPS`、`DEBUG_LEFTOVERS`、`SECRETS`、`CONFLICT_MARKERS`、`TODO_MARKERS` です。

振る舞いはデータとして書けます。`cases` テーブルは実行可能な仕様例です。`forall` はシード固定のプロパティテストで、`int`、`string`、`one_of`、`bool` から入力を生成し、失敗したら最小の反例まで縮小（shrink）して報告します。シードが同じなら、どのマシンでも同じ入力が生成されます。

アーキテクチャ境界も 1 行で書けます。`files "src/domain/**" must not import "src/infra/**"` は TypeScript/JavaScript、Python、Rust、Go、Java、Kotlin の import を解析し、相対パスも解決したうえで判定します。`trace "tests/**"` は要件 ID に言及するテストが少なくとも 1 つあることを保証し、`each "migrations/{v}.up.sql" requires "migrations/{v}.down.sql"` は対になるファイルの存在を確かめます。

## tier で関所の重さを変える

作るものによって、壊れたときの被害は違います。食品工場の異物検査機で自動車のブレーキ性能は測れません。meta-lang では `tier` を宣言すると、コンパイラが受け入れる仕様そのものが変わります。

| 作る対象 | 壊れたときの被害 | tier | 典型的なゲート |
|---|---|---|---|
| 使い捨ての試作、社内集計スクリプト | 手元ですぐ直せる | `prototype` | ビルド通過、疎通確認、秘密情報の混入なし |
| 画面や日常的な機能開発 | 利用者が迷う | `standard` | テスト、lint、境界チェック、抜け道の禁止 |
| 認証、決済、DB マイグレーション | 金銭と信用の事故 | `critical` | 上記すべてに加えて、テストへのトレース、ロックされた物差し、プロパティテスト、往復検査 |

`critical` では、`protect` の宣言、全要件への ID と `trace`、全コマンドへの明示的な `timeout` が必須になり、`advisory`（警告止まり）は使えなくなります。1 ファイルも対象にしない glob は「何も検査していないのに合格」になるので失敗扱いです。走らせるモデルは同じでも、出口の関所を差し替えるだけで速度と安全性を両立できます。

## インストール

```sh
# ビルド済みバイナリ（Linux / macOS、x86_64 / arm64）
curl -fsSL https://raw.githubusercontent.com/karamage/meta-lang/main/install.sh | sh

# ソースからビルド（Rust 1.88 以上）
cargo install --locked --git https://github.com/karamage/meta-lang meta-lang
```

`meta` コマンドがインストールされます。`git` が `PATH` にある必要があり、仕様内のコマンドは `sh` 経由で実行されます。

## クイックスタート

```sh
cd your-repo
meta init                            # Rust / Node / Python / Go を判別して gate.meta を生成
meta check --allow-ruler-changes     # 未コミットの仕様を調整しながら試す
meta lock                            # 仕様と保護ファイルをピン留め（人間が実行する）
git add gate.meta meta.lock && git commit -m "Add quality gate"
meta check                           # 以降はエージェントも CI もこれを実行する
meta init --claude                   # 任意：Claude Code のフックに組み込む
```

仕様ファイル自体も物差しの一部なので、未コミットの変更は `meta check` で改ざんとして扱われます。仕様を変えたら `meta lock` し直してコミットすれば、ゲートは再び通ります。

## コーディングエージェントと組み合わせる

Claude Code では `meta init --claude` を実行すると、`.claude/settings.json` に 2 つのフックが追加されます。既存の設定はそのまま残ります。

`PreToolUse` には `meta hook claude-guard` が入ります。保護ファイルへの `Edit` や `Write`、それらを書き換えそうな `Bash` コマンドを、実行される前に拒否します。

`Stop` には `meta hook claude-stop` が入ります。エージェントが作業を終えようとした時点でゲートを実行し、不合格ならエージェント向けレポートを差し戻して作業を続けさせます。合格するまで止まれません。`--max-blocks N` を付けると、N 回連続で失敗した時点で人間に制御を返します。

ほかのエージェントでも、終了コードとテキストだけで同じループを組めます。

```sh
until meta check --format agent > feedback.txt; do
  your-agent --prompt "$(cat feedback.txt)"
done
```

CI ではベースブランチと比較するので、コミット済みの改ざんも検出できます。

```yaml
- uses: actions/checkout@v4
  with:
    fetch-depth: 0
- uses: karamage/meta-lang@v0.1.0
  with:
    spec: gate.meta
```

詳しくは [docs/agents.md](docs/agents.md) を参照してください。

## 言語の早見表

| 構文 | 意味 |
|---|---|
| `spec name { ... }` | 1 ファイル 1 ゲート |
| `tier prototype \| standard \| critical` | コンパイラの厳しさ |
| `base "origin/main"` | 追加行や変更ファイルの比較基準（既定は `HEAD`） |
| `protect "glob", ...` | エージェントが変更してはいけないファイル |
| `let name = "glob" \| /regex/ \| [..]` | 名前付きの値 |
| `req ID "title" { ... }` | 要件。ID 付きの検査のまとまり |
| `doc "..."` / `trace "glob"` | 背景の説明 / glob 内のどこかが ID に言及していること |
| `file "path" exists` / `absent` | ファイルの有無 |
| `files G [except G] must contain P` | 選んだ全ファイルがパターンを含む |
| `files G must not contain P` | どのファイルも含まない（該当箇所をすべて報告） |
| `files G must have at most N lines` | 行数の上限 |
| `files G must not import "module", ...` | アーキテクチャ境界 |
| `added lines in G must not contain P` | 差分だけを見る禁止ルール |
| `each "a/{x}.up" requires "a/{x}.down"` | キャプチャ付きの対応ルール |
| `run "cmd" [in, timeout, env, stdin] expect ...` | コマンドと期待値 |
| `cases "cmd {col}" { \| col \| stdout \| exit \| ... }` | 例示テーブル |
| `forall x in int(0, 9), s in string(1, 8) { run ... }` | 縮小付きプロパティテスト |
| `hint "..."` / `advisory` | 直し方の文言 / 失敗させず警告にする |

言語リファレンスは [docs/language.md](docs/language.md)、診断コードの一覧は [docs/diagnostics.md](docs/diagnostics.md)、サンプルは [examples/](examples/) にあります。

## 設計の 3 原則

1. 縛るのは途中の手順ではなく出口。手順はイレギュラーなタスクで壊れますが、ゴール条件は壊れません。
2. 測られる側に物差しを触らせない。保護はシェルスクリプトの後付けではなく、言語の一部として持ちます。
3. 判定は数秒で、決定論的に、直し方付きで返す。静的チェックはミリ秒で終わります。正確なエラー文こそが最良のプロンプトです。

meta-lang 自身もこの言語でゲートしています。[`gate.meta`](gate.meta) を見てください。

## よくある質問

形式検証なのか、とよく聞かれます。違います。meta-lang が検査するのはコードベースと振る舞いの観測可能な性質で、全実行パスについての証明ではありません。リンターと TLA+/Dafny の中間に位置し、証明よりずっと安く書けて、自然言語よりずっと正確です。

シェルスクリプトで十分では、という疑問もあると思います。書けますが、いずれ物差しの保護、diff の解析、タイムアウト、読みやすい失敗出力、テストランナーを自前で作り直すことになります。そしてスクリプトの typo には、黙って合格したときに初めて気づきます。meta-lang はそれを全部持っていて、typo はコンパイラが弾きます。

エージェントが `meta lock` を実行したら意味がないのでは、という点については、`claude-guard` がそのコマンドを止めます。さらに `meta.lock` 自体も git diff で保護されているので、ロックし直すと保護ファイルの変更として検出されます。CI で `origin/main` と比較すれば、コミット済みの改ざんも捕まえられます。

## ライセンス

[MIT](LICENSE-MIT) または [Apache-2.0](LICENSE-APACHE) のデュアルライセンスです。

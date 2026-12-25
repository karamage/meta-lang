# blood の調査と meta-lang への機能導入

2026-12-25 ｜ 実装済み（CHANGELOG の Unreleased） ｜ 調査対象は [anomalyco/blood][repo] の `36af05b`（MIT）

## 1. 何を取り込んだか

blood はコンパイラ、標準ライブラリ、検証ライブラリを 1 つのリポジトリで開発している言語です。meta-lang に役立つのは言語機能ではなく、**検査そのものを疑う仕組み**でした。

| blood の仕組み | meta-lang での形 | 利用者が確認できること |
|---|---|---|
| [`break_gate.blood`][break]: わざと壊した変異を見逃す検証は、何も証明していない | `meta mutate` | 仕様に書き忘れた条件と、それを見逃す最短の操作列 |
| [`linear.blood`][linear]: 並行な呼び出し履歴の線形化可能性。Wing–Gong の探索と Lowe のメモ化、結果不明の呼び出し | `meta linearize` | 本物の並行実行が `machine` のとおりだったか。違えば最初に説明できなくなる呼び出し |
| [`dual-accept-ratchet.tsv`][ratchet]: 件数の上限を固定し、増加だけを拒む | `files … must contain … at most N times` | 既存の負債は通し、増えたら落とす |
| [`docs-budget.tsv`][budget]: エージェント向け文書のサイズ上限 | `files … must have at most N bytes` | `AGENTS.md` が膨らまない |
| [`kaizen-check`][kaizen]: 文書の参照先を機械で検査 | `files … must have live links` | 相対リンク、見出し、行番号の参照先が実在する |

すべて Rust で独自に実装しました。blood のソースは転載していません。実行時の依存も増えていません（`gate.meta` の `ZERO_RUNTIME`）。

## 2. 移植ではなく変えた点

### `meta mutate`

- blood では、壊した変異を人が書きます。meta-lang は仕様が式として手元にあるので、変異を自動で作ります。
- 自動生成すると、元と動作が同じ「等価な変異」が混ざります。全探索が終わっている場合に限り、状態グラフ全体を比べて等価と判定します。探索が打ち切られたときは `UNDECIDED` とし、点数を下げる側に数えます。
- 条件（`invariant` や `law` など）は変異させません。条件を弱めた仕様が通るのは当たり前で、何も教えてくれないからです。

### `meta linearize`

- 仕様は書き足しません。すでにある `machine` を、全ステップを一度に実行する逐次仕様として使います。
- 失敗の説明は、履歴を任意に削って縮めるのではなく、時刻で切った接頭辞にします。線形化可能性は接頭辞について閉じているので、二分探索で「最初に説明できなくなった戻り」が決まります。呼び出しを勝手に抜くと、たとえば入金の記録が消えて別の失敗に化けます。
- 履歴の書き間違いは合格にしません。未知のキー、`ok` の欠落、同じ `process` の重なり、空の履歴は終了 2 です。
- キーごとに履歴を分割する最適化は見送りました。`machine` の状態がキーごとに独立かどうかを先に証明する必要があります。

### 件数の上限

- 上限は `gate.meta` に書きます。保護対象なので、エージェントが自分の変更を通すために上げることはできません。
- `meta diff` は、上限を上げる変更を破壊的変更、下げる変更を非破壊として報告します。
- blood はファイルごとに上限を持ちますが、ここでは選択したファイル全体の合計にしました。ファイルを分割しただけで落ちないようにするためです。

## 3. 見送ったもの

| 仕組み | 理由 |
|---|---|
| 入力が同じなら前回の合格を再利用するキャッシュ | 手元のキャッシュはエージェントが書き換えられます。`run` を省略した合格は、改ざんに強いという meta-lang の前提を崩します |
| 言語機能（所有権、効果、バックエンド） | meta-lang は仕様とゲートの言語で、実装言語ではありません |
| Web リンクの検査 | 判定が他人のサーバーの状態に左右されます |

## 4. 自分たちに使って見つかったもの

- `examples/escrow` の要求は「係争中は資金を凍結する」と題していましたが、それを確かめる条件がありませんでした。係争中の `release` を許す変異が検証に通ったことで分かり、`transition` を 2 つと `ensure` を 1 つ足しました。
- README と設計メモに、切れたリンクが 5 件ありました。
- `meta diff` は、`at most N lines` の上限を厳しくする変更を「検査の削除」と報告していました。

## 5. 確かめ方

- `meta linearize` の判定は、定義をそのまま書いた総当たりと、ランダムな履歴 4,000 件で突き合わせています。失敗時の接頭辞についても、最後の戻りの直前までは説明でき、その戻りで説明できなくなることを同じ総当たりで確かめます。
- `meta mutate` は、等価、生存、判定不能、使われていない公平性、役に立っていない条件のそれぞれを、答えの分かる小さな仕様でテストしています。
- このリポジトリの [`gate.meta`](../gate.meta) が、実スレッドの履歴、売り越しの履歴、2 つの例の変異テスト、全 Markdown のリンクを毎回検査します。

[repo]: https://github.com/anomalyco/blood
[break]: https://github.com/anomalyco/blood/blob/36af05bef418bd02360a82484349c9dba6276833/pkg/verify/break_gate.blood
[linear]: https://github.com/anomalyco/blood/blob/36af05bef418bd02360a82484349c9dba6276833/pkg/verify/linear.blood
[ratchet]: https://github.com/anomalyco/blood/blob/36af05bef418bd02360a82484349c9dba6276833/tools/dual-accept-ratchet.tsv
[budget]: https://github.com/anomalyco/blood/blob/36af05bef418bd02360a82484349c9dba6276833/tools/docs-budget.tsv
[kaizen]: https://github.com/anomalyco/blood/blob/36af05bef418bd02360a82484349c9dba6276833/tools/kaizen-check

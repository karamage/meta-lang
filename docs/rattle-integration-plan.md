# Rattle の調査と meta-lang への機能導入計画

2026-12-19 ｜ 設計案 ｜ 対象は meta-lang v0.2.2。新しい出力項目・オプション・構文はすべて提案段階。

## 1. 最初に直すこと

**検証に合格したとき、何を、どの前提で、どこまで確かめたかを、条件ごとに追えるようにする。** 最初の変更は Markov 解析の誤合格を止めること。現行版では、全状態を探索しても、99 パーセンタイルが 919 の待ち時間を 490 と報告し、上限 512 に合格する例がある。

| 優先度 | 取り込む機能 | 利用者が確認できる結果 |
|---|---|---|
| P0 | 定量判定の成立条件と、外部形式へ変換できる範囲の検査 | 未探索の遷移や計算途中の確率を根拠に合格しない。変換できなかった条件が出力に残る |
| P1 | 検証条件ごとの結果・前提・根拠を記したレポート | CI とエージェントが、全探索、境界サンプル、未達の目標、実装テストの実行有無を区別できる |
| P1 | 検証条件と前提の差分 | 同じ名前のまま性質を弱めたり、公平性の仮定を追加したりした PR がレビュー対象になる |
| P2 | 純粋関数の事前・事後条件と、共通仕様を使った比較テスト | 呼び出し側と関数本体のどちらで契約が破れたか、具体的な引数で説明できる |

最初のリリース候補は P0 のみで成立する。P1 は既存の JSON に追加する形で段階導入する。P2 の言語拡張は、既存の `law` で書ける検査と比較してから判断する。

## 2. 調査したものと採否

- [Rattle 初回公開版][r-rev]（`3237c1496bb7566637d2bacf51c67d8c984d4e56`）を部分取得。ファイル一覧から、契約の読み取り、証明の生成と再検査、AnTT の診断とテスト、バックエンドの保証範囲、x86 モデル、実例を選んで静的に調べた。Rattle のビルド、証明の再実行、性能評価は行っていない。[公開元][r-readme]は研究プレビューで保守予定がなく、未監査と明記している。
- [meta-lang v0.2.2](https://github.com/karamage/meta-lang/tree/cb4738da140475c152daf0c5a1bc6acd99badfa8) を Rust 1.88 でビルドし、既存例と一時仕様で CLI を実行した。外部形式は出力テキストを調べた。TLC・Z3 の実行結果は含まない。
- [gate.meta](../gate.meta) の `ZERO_RUNTIME`、`LAYERED_COMPILER`、`MCP_PARITY` を維持する。Rust で独自に実装し、Rattle、AnTT、Lean、Bazel を依存に加えない。ソースや例の転載は計画に含めない。将来流用する場合は [LICENSE][r-license] と [NOTICE][r-notice]、該当部分の第三者表示を確認する。

### Rattle で参考にした設計

| 調査対象 | 上流の仕組み | meta-lang への適用 |
|---|---|---|
| [契約の記法][r-guide]・[契約の意味][r-contract]・[句の読み取り][r-clauses] | 引数の前提と戻り値の条件を宣言できる。停止、許される作用、正常に戻ったときの性質を区別する | P2 で純粋な `fn` に限定して導入を検討。既存の機械の `require`・`ensure`・`old` は維持し、停止性の証明は約束しない |
| [導出の検査][r-checker]・[未検査の主張を拒否するテスト][r-claims] | 生成した導出を検査し、残る証明課題を取り出す。検査が届かない `prove!` を拒否する | P0 で出力対象と実際の変換を突合。P1 で既存の宣言数検査を個々の性質まで広げる |
| [検証の前提と既知の限界][r-threat]・[外部関数のテスト][r-ffi] | 外部関数について仮定した契約を `.verdict.axioms` に残し、許可外の依存を検出する | P1 で公平性、障害、スレッド数、探索設定を明示。`bind` は実装を観測したテストとして別に記録する |
| [AnTT の公理依存テスト][a-axioms]・[診断データ][a-data] | 全体の判定と宣言ごとの依存を分け、診断の原因や対象をデータとして保持する | P1 で性質ごとの実効前提と警告を JSON 化。メッセージの文字列解析を不要にする |
| [バックエンドの保証][r-back]・[x86 モデル][r-x86] | 中間表現から実行環境まで、保証する変換と信頼する環境を区別する | P0 で TLA+・SMT-LIB の変換範囲を明示。モデルの成立、外部式の生成、ソルバーの結果を分ける |
| [再検査手順][r-recheck]・[AnTT の別検査器][a-core] | 生成側から離れて、対象と主張を照合し再検査する経路がある | P1 で同じ仕様・設定での再実行に必要な情報を残す。`meta trace --replay` が検査するのは個別の経路。全探索の再確認には再探索が必要 |
| [式コンパイラ][r-expr]・[zlib][r-zlib]・[ランダムテスト][r-random] | 小さな参照実装を基準に複数の実装を検証する。テスト対象自身による正解ログの再生成を避ける | P0 で手計算可能な確率モデルを基準にする。P2 で同じベクトル・操作列を複数実装に渡し、各実装を仕様と照合する |
| [クエリの再利用判定][r-query]・[検証中のファイル変更テスト][r-swap] | 処理ごとに再利用条件を定め、読み取った版の取り違えをテストする | まず `include` 込みで検査した入力を特定する。永続キャッシュは無効化条件と性能上の必要性を確認するまで保留 |

Rattle の定理は MIR を起点にしており、ソースから MIR への変換や実機とモデルの一致には前提がある。meta-lang が担う範囲は [仕様の検証](language.md#what-meta-verify-proves) と [実装への適合テスト](language.md#conformance-bind)。この境界を保ち、依存型理論、所有権証明、証明タクティクス、機械語バックエンド、CPU モデルの導入は見送る。

## 3. 現行版で再現した問題

以下のファイル名は再現用の仮名。各コード片をその名前で保存し、ビルドした `target/debug/meta` を `meta` として実行する。A・B は meta-lang 独自の定量解析で見つかった問題で、Rattle から採るのは判定の前提を検査する考え方である。

### A. 探索打ち切りで合計コストが半分になる

`cost.meta` では、終了までに必ず 10 のコストが 2 回かかる。

```meta
spec costtest {
  machine Job {
    state { n: Int where self in 0..=2 }
    init { n: 0 }
    terminal { n == 2 }
    action advance() cost latency = 10 {
      require n < 2
      step { n = n + 1 }
    }
    expect cost(latency) <= 15
  }
}
```

| 操作 | 現行の結果 | 修正後 |
|---|---|---|
| `meta verify cost.meta` | 終了 2、E0542、平均 20 | 維持 |
| `meta verify cost.meta --depth 1` | 終了 0、平均 10、上限 15 に合格 | 判定不能、終了 2。深さと未探索の遷移を示す |
| `meta verify cost.meta --max-states 2` | 終了 0、平均 10、上限 15 に合格 | 判定不能、終了 2。状態数の上限を示す |

[探索処理](../src/verify/machine/explore.rs) が次の状態を追加できず、`ex.complete[sid]` を偽にする。[呼び出し側](../src/verify/machine/mod.rs) はその情報を [Markov 解析](../src/verify/markov/mod.rs) に渡さない。結果として、出辺が記録されなかった `n = 1` が確率 1 の吸収状態になる。JSON では `exhaustive: false` と `expects_proved` に入った上限が同居する。

### B. 全探索でも分布の末尾が切り捨てられる

`tail.meta` では、1 回につきコスト 1、確率 1/200 で終了する。成功までの回数を T とすると、k 回後も続く確率は `P(T > k) = (199/200)^k`。

```meta
spec tail {
  proof exhaustive
  machine Wait {
    state { done: Bool }
    init { done: false }
    terminal { done }
    action retry() weight 199 cost ticks = 1 {
      require not done
      step { done = false }
    }
    action finish() weight 1 cost ticks = 1 {
      require not done
      step { done = true }
    }
    expect cost(ticks, p99) <= 512
  }
}
```

`meta verify tail.meta --format json` は終了 0、2 状態・2 遷移、平均約 200、p99 は **490**。実際は 512 回を超える確率が約 7.681%。918 回では約 1.0037%、919 回では約 0.9986% なので、**p99 は 919** で上限を超える。

[`absorption_cost_cdf`](../src/verify/markov/mod.rs) は最大 512 回で止まり、その時点までに終了した確率の合計で分布を割り直す。この例では約 92.32% の部分だけで全体を代表させている。全状態の列挙と、確率の計算が十分に進んだことは独立に判定する必要がある。

### C. 変換時に `choose` の束縛が消える

`pick.meta` に対して `meta verify` は 3 状態・2 遷移を確認した。

```meta
spec pick {
  machine Draw {
    state { n: Int where self in 0..=2 }
    init { n: 0 }
    terminal { n > 0 }
    invariant Nonnegative { n >= 0 }
    action draw() {
      require n == 0
      step {
        choose v in 1..=2
        n = v
      }
    }
  }
}
```

- `meta compile pick.meta --emit tla` は `n' = v`、`--emit smt2` は `(define-fun next_n () Int v)` を出力した。どちらも `v` を束縛していない。[`ActionDecl::step()`](../src/syntax/ast.rs) が返すのは代入一覧だけで、[TLA+](../src/emit/tla.rs) と [SMT-LIB](../src/emit/smt.rs) の変換がその一覧を使う。
- [Ticket](../examples/distributed/ticket_loophole.meta) では TLA+ の TLC 用コメントが性質を 3 件列挙するが、`RefundOnlyAfterBooking` と `FlexCanRefund` は未変換。[ReplicatedCache](../examples/distributed/cache_recovery.meta) の SMT-LIB は 2 操作ともスキップし、実際の `(check-sat)` は 0 件。スキップ理由はコメントにある。CI では予定件数と実出力を比較したい。

### D. 性質の中身を変えても差分に出ない

[Worker](../examples/concurrency/retries.meta) を一時 Git リポジトリの `gate.meta` としてコミットし、次の変更をそれぞれ元の版に対して試した。どちらも `meta diff --base HEAD --json` は `items: []` を返した。

1. `property Completes` に `assume { strong fair succeed }` を追加する。
2. `Completes` の式を `eventually job == Done` から `eventually true` に置き換える。

[現在の比較](../src/intel/diff.rs) は活性の性質について名前の削除を検出する。同名の主張の変更と、その主張が使う [実効的な公平性](../src/verify/machine/live.rs) の変更もレビューで確認できるようにする。

## 4. 実装順と受け入れ条件

### PR 1 · P0　不完全な確率モデルでの合格を止める

1. [機械の検証](../src/verify/machine/mod.rs) で `inputs_complete`、探索打ち切り、各状態の展開状況を確認する。最初の版は不完全なグラフでの定量判定を一律に保留する。残った辺の重みだけで確率を再配分する場合も対象にする。
2. `expect` があれば対象の位置と原因を示す判定不能の診断で終了 2。閾値違反が確定したときの E0542 と区別する。重み・コストの集計だけなら、集計不能の警告を出し、数値や「合格」を載せない。既存の [`proof exhaustive`](language.md#proof-policy) による E0509 は維持する。
3. [レポート](../src/report/mod.rs) で `markov` の未指定と分析不能を区別する。診断コードは [一覧](diagnostics.md) とソースの空きを確認して確定する。

**合格条件**　A の 3 ケースに加え、入力サンプリング、分岐の片方だけ未展開、正規の終端、初期状態が終端、上限ぴったりで全探索完了をテストする。上限の指定だけではエラーにしない。`meta check` は必須の `expect` が判定不能なら外部コマンドを起動しない。

### PR 2 · P0　確率分布と数値計算の誤差を扱う

- [Markov 解析](../src/verify/markov/mod.rs) で終了済みの確率、未終了の確率、枝刈りや丸めによる誤差、停止理由を保持する。未終了分を捨てて合計を 1 に戻す処理、目的の分位に届かないときに最後の値を返す処理を取り除く。
- `p99 <= b` は `P(総コスト <= b) >= 0.99` で判定できる。非負コストでは b をすでに超えた経路が後から条件を満たすことはない。確率の下限が 0.99 以上なら合格、上限が 0.99 未満なら違反、間にまたがれば計算を続ける。予算切れなら判定不能。分位点の値そのものを出す場合は、直前とその値で境界を挟むことを確かめる。
- 吸収の有無は到達可能な閉じた強連結成分から判定する。反復中に吸収確率が一定値を超えたかで平均の意味を切り替えない。吸収までの総コストと定常状態での 1 ステップ当たりのコストを明記し、混在する場合は未対応の指標を保留する。
- 平均・確率についても反復上限と収束を区別する。まず有限の非巡回グラフは逆順に集計し、循環がある場合は残りの寄与を評価できる場合だけ合否を出す。残りの確率が小さくても、残りのコストが小さいとは限らない。浮動小数点の誤差を含む区間と [比較演算の許容差](../src/syntax/ast.rs) を分けてテストする。

**合格条件**　B は上限 512 で E0542、918 で違反、919 で合格。計算予算を意図的に減らしたテストでは、根拠の足りない値を `expects_proved` に入れない。[PaymentRetry](../examples/performance/payment_sla.meta) は 7 状態・6 遷移、平均遅延 57.04、p95 は 170、p99 は 320、6 条件合格を維持する。

### PR 3 · P0　変換できなかった検証条件を残す

1. [出力処理](../src/emit/mod.rs) に変換対象、生成物、未対応理由を持つ結果型を追加する。局所的には `step` 全体を参照し、まず `choose`、`await`、複数ステップの対応可否を判定する。対応するまでは明示的に除外する。
2. TLA+ は 1 操作でも欠けると `Next` が別のモデルになるため、該当機械の出力を止める。独立に変換できる他の機械は残す。未対応の性質は TLC 用コメントからも除外する。SMT-LIB は個々の法則・保存条件ごとに処理し、定義の生成と証明課題の生成を区別する。
3. 通常出力はコメントと標準エラーの要約を維持し、機械可読な一覧を別ファイルに書く `--coverage-out FILE` と、必須対象に欠落がある場合に終了 2 にする `--require-complete` を提案する。完全性は形式ごとに列挙した対象について定義する。対象外の条件も一覧に明示し、対象が 0 件の厳格実行は成功にしない。
4. 変換した式を外部ツールで検査する工程は任意のままにする。SMT の整数と meta-lang の検査付き 64 ビット整数、ゼロ除算、関数の型制約、TLA+ の `ensure` が遷移を絞る場合を監査する。対応範囲外の式を同値と扱わない。

**合格条件**　C で自由変数を生成しない。Ticket の TLC 用コメントと生成した性質の一覧が一致する。ReplicatedCache では SMT の課題 0 件と理由 2 件を返す。[Escrow](../examples/escrow/escrow.meta) の SMT は法則 1 件と保存条件 4 件。決定表 `fee` は関数定義として数える。外部ツール利用時はプロセスの終了、構文エラー、回答数、各回答を検査し、空出力を成功にしない。

### PR 4 · P1　検証条件ごとに結果と前提を記録する

[ProofCertificate](../src/verify/mod.rs) にはすでに `exhaustive`、`vacuous`、探索範囲、証跡がある。現行の [CLI](../src/main.rs) は検証成功時の警告を人間向けにだけ出す。たとえば `meta verify examples/concurrency/retries.meta --depth 3` は 5 状態・6 遷移で W0541 を出すが、JSON には `verified: true`、空の `reachable_witnesses` と探索範囲があり、未達の目標名が残らない。

以下は同じ実行で追加する項目の例。既存の `schema: 1` とフィールドの意味を維持し、新規部分だけ版を持たせる。

```json
{
  "evidence": {
    "version": 1,
    "results": [
      {
        "id": "JOB-001/Worker/reachable/RetriedTwice",
        "status": "not_found_within_bounds",
        "method": "bfs",
        "limits": { "depth": 3, "max_states": 5000 },
        "reasons": ["depth"],
        "diagnostics": ["W0541"]
      }
    ]
  }
}
```

| 対象 | 必ず残す情報 | 混同を防ぐ例 |
|---|---|---|
| 全体 | CLI 版、実際に読み取った仕様と再帰的な `include` の [既存ダイジェスト](../src/verify/machine/record.rs)、有効な上書き設定 | 同じファイルでも深さが違えば実行条件が違う |
| 法則・決定表・関数 | 列挙、厳密な区間分割、サンプル、型検査の別。件数、空虚な成立、参照した定義 | Escrow の `FeeNeverExceedsAmount` は 24 例のサンプル。`fee` は同じ 24 件でも厳密な区間分割 |
| 機械の各性質 | 条件の種類と位置、探索の完全性、実際に適用した公平性・故障仮定、スレッド上限、対称性削減 | ReplicatedCache の `fault commit` は `CacheCatchesUp` にだけ適用。宣言上の `fair` と上書きを区別する |
| 到達目標・シナリオ | 到達と手数、範囲内未達、全探索で到達不能、シナリオの成否 | Worker の通常実行は 10 状態・10 遷移で 4 手の証人を得る。深さ 3 では到達不能と断定しない |
| 定量条件 | 計算方式、指標、閾値、値または区間、停止理由 | 状態の全探索だけでは p99 を確定しない |
| 実装との適合 | 生成数、実行数、合否、スキップ理由、失敗ログへの参照 | Escrow の `verify` で生成した 24 ベクトル・34 トレースは未実行。実行結果は [`check`](../src/engine/conform.rs) が記録する |

実装は `verify` が条件の結果を作り、`engine` が実行結果を持ち、`report` が表示する。CLI は [読み込み済みの入力](../src/driver.rs) を使い、報告時にファイルを読み直さない。診断はコード、対象 ID、相対パス、位置、理由を保持する。失敗時は既存の診断 JSON も維持する。ID は要件・機械・種類・名前を使い、無名条件の重複も区別する。

**合格条件**　宣言と結果の対応を照合し、未達や未評価を暗黙に捨てない。評価を中断した場合は原因を残す。経過時間を除いて同一入力・設定で同一順序となり、`include` だけの編集でダイジェストが変わる。[MCP](../src/mcp.rs) の `meta_verify` が呼ぶ agent 出力でも未達の名前と理由が読める。既存のトレース形式、ログ、ロックは変更しない。

### PR 5 · P1　前提の変更をレビューに出す

[差分処理](../src/intel/diff.rs) は現在、両版の本文を共通の作業ディレクトリでコンパイルする。先に各リビジョンの `include` をその版から解決する。片方が読めないときは比較不能として報告する。次に位置・空白・コメントを除いた構文、参照先の定義、実効的な仮定を PR 4 の ID で比較する。

- 既存の削除判定を維持し、`proof exhaustive` の解除、全探索からサンプルへの後退、必須条件の削除は `breaking` とする。
- 同名の式、`assume`、既定の公平性、クラッシュ設定、境界値の変更は、新旧を示して `review_required` とする。一般の式の強弱を自動判定しない。
- D の 2 例、共有関数だけの変更、入れ子の `include`、書式だけの変更をテストする。書式だけなら入力ダイジェストが変わっても意味上の差分は 0 件。

### PR 6 · P2　純粋関数の契約を試す

次の現行構文では `meta verify` が終了 0 になる。`proof exhaustive` が確認した法則は `flip(0)` の 1 件である。法則を `forall x in Bit: flip(x) == 1 - x` に替えると、`x = 1` で戻り値が型を外れ、E0507、終了 2 になる。[静的な型検査](../src/sema/check.rs) と [具体的な呼び出し時の検査](../src/sema/eval.rs) の違いが分かる。

```meta
type Bit = Int where self in 0..=1
fn flip(x: Bit) -> Bit = x + 1
spec bits {
  proof exhaustive
  law AtZero { flip(0) == 1 }
}
```

まず `law` で全入力を検査する例と、呼び出し元・関数定義の両方を指す診断を追加する。複数引数の関係や戻り値の条件を何度も書く場合に、次の構文を試す。

```meta
fn remaining(stock: Bit, used: Bit) -> Bit
  require used <= stock
  ensure result + used == stock
  = stock - used
```

契約付き関数だけに検証条件を生成する。具体的な呼び出しでは前提違反を呼び出し側に、戻り値や事後条件の違反を関数側に報告する。独立検査では前提を満たす入力を [法則の列挙処理](../src/verify/law.rs) で調べる。前提を満たす例がない場合、サンプルしかない場合、評価に失敗した場合を区別する。`proof exhaustive` では不完全・空虚な検査を許さない。

**採用条件**　契約のない既存関数の挙動を維持する。`result` の名前衝突、再帰や契約の循環、評価予算、未使用の契約付き関数、`include`、整形、LSP、外部形式の扱いを決める。呼び出し時だけの診断で十分なら構文追加は見送る。

### PR 7 · P2　同じ仕様を使って複数の実装を比較する

[Escrow](../examples/escrow/escrow.meta) のベクトルと操作列を一度生成し、既存実装と 1 箇所だけ結果を変えたテスト用実装に同じ順で渡す。実装ごとにモデルとの一致を判定し、同じ誤りを持つ 2 実装も検出する。最初は Rust の統合テストで行い、複数の `bind` を書く構文は追加しない。

**合格条件**　機械の失敗は既存の縮小と `--save-failure` を通し、`meta trace --validate-log` で同じ失敗を確認する。期待値は手計算した小さな例でも照合する。テスト実行数やログの再生成功から実装全体の正しさを推論しない。

## 5. リリース前の確認

- [ ] PR 1・2 は A・B と PaymentRetry、PR 3 は C と既存エクスポーター、PR 4・5 は Worker・ReplicatedCache と D で回帰を確認する。失敗時と判定不能時も終了コード、診断位置、JSON、agent 出力を検査する。
- [ ] [既存の TLC 比較](../scripts/tlc-crosscheck.py) は性質を別途組み立てて追記するため、実際に出力された性質をそのまま TLC に渡すケースも加える。外部形式変更時は [貢献手順](../CONTRIBUTING.md#validating-the-exporters) に沿って任意環境で TLC・Z3 と照合する。
- [ ] [Quint 導入計画](quint-integration-plan.md) のうち [v0.2.2 で実装済み](../CHANGELOG.md) の型付きトレース、ITF、シナリオ、オフライン検査を再利用する。証跡の追加で探索グラフを複製しない。ReplicatedCache の 314 状態・1,741 遷移と、400 状態を超える例で件数・メモリ・実行時間を比較する。
- [ ] [言語仕様](language.md)、[診断一覧](diagnostics.md)、[エージェント向け手順](agents.md)、日英 README、CLI ヘルプを各機能の PR で更新する。特に Markov の判定不能を終了 2 とする変更はリリースノートに明記する。
- [ ] Rust 変更時は `meta index plan` と `meta index set` で `meta.index` を更新する。[テスト](../tests/formal.rs) は保護対象なので PR に変更内容を明示し、メンテナーによるロック更新後にゲートを再実行する。Rust 1.88 以上で `cargo build --locked`、`target/debug/meta check gate.meta --base origin/main --format agent` を実行する。

[r-rev]: https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56
[r-readme]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/README.md
[r-license]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/LICENSE
[r-notice]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/NOTICE
[r-guide]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/docs/GUIDE.md#L9-L108
[r-contract]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/compiler/proving/statements/README.md#L1-L45
[r-clauses]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/compiler/proving/statements/src/clauses.rt
[r-checker]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/logic/checker/README.md
[r-claims]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/tests/prover/claims.sh
[r-threat]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/docs/THREAT_MODEL.md
[r-ffi]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/tests/programs/assuming/variants.sh#L6-L30
[a-axioms]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/antt/crates/antt/tests/cli_axioms.rs#L205-L250
[a-data]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/antt/docs/elaborator/messages-as-data.md
[r-back]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/compiler/backend/refinement/README.md
[r-x86]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/x86-model/README.md
[r-recheck]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/bootstrap/recheck/README.md
[a-core]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/antt/docs/core-checker.md
[r-expr]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/examples/exprc/README.md
[r-zlib]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/examples/zlib/README.md
[r-random]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/tests/random/README.md
[r-query]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/compiler/driver/src/query.rt#L265-L298
[r-swap]: https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/tests/prover/swapped.sh

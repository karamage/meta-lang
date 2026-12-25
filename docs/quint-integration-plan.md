# Quint の調査と meta-lang への機能導入計画

2026-12-13 調査・設計案 ｜ 対象は状態機械の検証、再現、実装との適合テスト。本文の新しいオプション、構文、形式はすべて提案段階。

## 1. 結論

**最初に、同じ初期状態と遷移に対して `verify`・`sim`・`trace` が同じ安全性判定を返すようにする。次に、`reachable` の達成経路や違反の反例を保存し、CI で再現できるようにする。** 最初の実用目標は [Worker](../examples/concurrency/retries.meta) の `RetriedTwice` を見つけ、その4手を手入力せずに再生し、回帰テストに残すこと。

| 優先度 | やること | 利用者にとっての完了条件 |
|---|---|---|
| P0 | 初期状態・評価エラーの扱いを統一し、入力の間引きによる誤判定を防ぐ | 下記3件の再現例が解消し、判定不能なときに成功やデッドロックと表示しない |
| P1 | 型付きトレース、厳密再生、到達目標の観測、限定した ITF 出力 | 失敗時も到達時も同じ CLI で再生できる。観測の未達と到達不能を区別できる |
| P2 | 名前付きシナリオ、縮小済み適合テストの保存、ログの事後検査 | バグを再発防止テストに変え、既存の `bind json` や記録済みの実データでも確認できる |
| P3 | 並行・対称性・活性への拡張、エディタ支援、探索の改善 | 対応できる範囲を明示し、実例と負荷測定を通った機能から公開する |

**採用の単位はユーザー操作と検証の意味論。** [gate.meta](../gate.meta) の `ZERO_RUNTIME` と `LAYERED_COMPILER` に従って Rust 内に実装する。Quint を通常ビルド、実行時、CI の必須依存には加えない。既存の決定表、型付き JSON 契約、アーキテクチャ検査、ADR、ロック、Cognition Index はそのまま利用する。

## 2. 調査範囲と判断の根拠

- Quint は [main の調査時点][q-rev]（`18a709556058137f54f94033e0580757aa9138a8`）を取得。[パッケージ][q-package] は 0.35.0 で、[変更履歴][q-changes] の未リリース変更も含む。CLI、型・効果検査、Rust 評価器、検証器との接続、VS Code、例、テスト、CI を静的に調査した。Quint 本体・外部検証器の実行や性能比較は行っていない。
- meta-lang は [v0.2.1 相当のソース](https://github.com/karamage/meta-lang/tree/b3a782285bd409e2b09af4aba34172300ca72623)（`b3a7822`）をビルドし、既存例と最小仕様で CLI の挙動を確認した。以下の実測値はこの版に限る。
- 取り込みの優先順位は、①誤った合否を防ぐ、②既存のユーザーが少ない変更で使える、③単一バイナリと決定性を保てる、④既存例で成否を判定できる、の順で決めた。実装コードの移植は想定しない。将来コードや例を転載する場合は [Quint のライセンス][q-license] と対象ファイルの表示を確認する。

### 機能ごとの比較

| Quint で確認したこと | meta-lang の現状 | 採否と理由 |
|---|---|---|
| [型・効果・モード解析][q-analyzer]は状態の読み書きや非決定性を区別し、[多重更新][q-updates]と [`nondet` の誤用][q-nondet]も調べる | [意味解析](../src/sema/check.rs)は純粋式、`step`、`choose`、`old` の文脈を分け、同じステップでの二重代入も検出する | P2 でシナリオの式に許す参照を明示する。アクション合成を持たない現状では汎用的な効果推論の費用が大きい |
| [言語仕様][q-lang]に多相型、値付き直和型、モジュールがある。[二相コミット例][q-2pc]では参加者数の違うモデルを使い分ける | [`include` と型](language.md#types)で型、関数、法則、定数を共有できる。列挙子はグローバル。`Int` は符号付き64ビット | 型・モジュール全体の変更は保留。設定違いで機械の複製が必要な実例を集め、まず検証設定の比較で足りるか調べる |
| [シミュレータ][q-sim]は初期状態から観測し、到達した試行数と停止条件を扱う。[探索処理][q-search]は未達の観測を否定した不変条件を検査する | [BFS](../src/verify/machine/mod.rs) は全目標を同じグラフで評価済み。`ReachWitness` は名前と手数だけ。[sim](../src/verify/machine/sim.rs) はアクション回数を集計 | P1 で `reachable` を両方に使う。検証器の再起動や同義の `observation` 宣言は不要 |
| [入力選択][q-picker]は区間や直積の全要素を実体化せずに値を選べる。[トレース選別][q-quality]は違反を優先し、違反時は短い経路を好む | `verify` と `sim` は固定の引数候補を使い、`sim` は最初の違反で止まる。`choose` は各組を展開する | P0 で候補の完全性を明示。P3 で遅延列挙と複数例の選別を測定する。ランダム探索の最短性は保証しない |
| [ITF][q-itf] は状態列を型別に表す。[MBT 用の記録][q-storage]には実行アクションと非決定的選択がある | [`trace`](../src/main.rs) はラベル入力、状態と差分は表示用文字列。[適合テスト](../src/engine/conform.rs) は呼び出し列を実装に送る | P1 で保存用の型付き記録を作り、ITF は外部向け変換に限定。P2 で実装の呼び出し列へ安全に投影する |
| [銀行の例][q-bank]は `run`・`then`・`expect` で途中の残高や失敗をテストし、[テスト実行器][q-test]は seed を記録する | [`cases`](language.md#cases-example-tables) はコマンドの入力例。`trace --file` は操作の列。[適合トレース生成](../src/verify/machine/traces.rs)はアクション網羅、最大128本の辺カバレッジ用トレース、乱歩と拒否確認を組み合わせる | P2 で途中の期待値を宣言できる回帰テストを追加。既存の自動生成と縮小を併用する |
| [モデルベーステストの解説][q-mbt]はモデルからテストを作る方向と、実行ログをモデルで検査する方向を区別している | `bind json` は実装を起動して検査する。[JSON 契約](language.md#typed-json-contracts)は値の型や述語を検査する | P2 で外部プロセスを起動せずに状態遷移ログを検査する。Quint 側の解説を既成のログ検査 CLI と解釈しない |
| [CLI][q-cli]は REPL、テスト、シミュレーション、検証を分離。[TLC と Apalache][q-verify]、[Lean と Veil][q-lean] で検査や証明を行う | [組み込み検証](language.md#what-meta-verify-proves)に LTL、`possibly`、公平性、対称性削減、Markov 解析がある。TLA+ と SMT-LIB を出力できる | 外部検証器の自動導入、証明合成、専用 REPL は保留。既存の [TLC 比較](../scripts/tlc-crosscheck.py)と Workbench を活用する |
| [LSP][q-lsp]は定義移動、参照、補完、名前変更に対応し、[解析ワーカー][q-worker]が文書版を管理する | [内蔵 LSP](../src/lsp.rs)は診断、ホバー、文書シンボル、整形に対応。診断は `compile_with_dir` を同期実行 | P3 で定義移動、参照、古い診断の破棄を優先。複数ファイルを変更する名前変更は名前解決が安定するまで保留 |
| [統合テスト][q-properties]で複数の実行系を同じ仕様に照らし、[CI][q-ci]で例と CLI 出力を検査する | [テスト](../tests/formal.rs)と [自己検査](../gate.meta)は充実しているが、3コマンド間でずれる例がある | P0 から同一入力の比較テストを組み込む。既存の Rust テストから実行できる |

## 3. 現行版で再現した問題

次の仕様を一時ディレクトリに置き、下記の各コマンドを実行した。表の数値は終了コード。`verify` の仕様エラーは 2、`sim` と `trace` の検出した違反は 1 なので、揃える対象は判定の内容と失敗位置である。

```meta
spec tiny {
  machine Counter {
    state { n: Int }
    init { n: 0 }
    invariant Defined { n > 0 }
    action advance() {
      require n == 0
      step { n = 1 }
    }
  }
}
```

```meta
spec inputs {
  machine Sample {
    state { n: Int }
    init { n: 0 }
    terminal { n == 8 }
    action pick(x: Int where self in 1..=9) {
      require x == 8
      step { n = x }
    }
  }
}
```

```sh
# A は tiny.meta、B はその invariant の式だけを差し替える。C は inputs.meta を使う。
meta verify tiny.meta
meta sim tiny.meta --runs 1 --steps 1 --seed 7
meta trace tiny.meta --steps 'advance'
meta verify inputs.meta
meta sim inputs.meta --runs 1 --steps 1 --seed 7
meta trace inputs.meta --steps 'pick(x: 8)'
```

| ケース | `verify` | `sim` | `trace` | 原因と修正の合格条件 |
|---|---|---|---|---|
| A 初期状態で `n > 0` が偽 | 2・E0531 | 1・E0531 | **0** | `run_guided_trace` が初期状態の違反を確認せずに進む。全経路で手数0の違反を返す |
| B `10 / (1 - n) >= 0` に変更。1手後にゼロ除算 | 2・E0534 | **0** | **0** | `check_step_safety` が `Ok(false)` のみを拾う。評価エラーの原因、位置、手数1を返し、成功を出さない |
| C 合法な入力は `8` だけ | 2・E0535 | 1・E0535 | 1・BLOCKED | 1〜9 から抽出した8値は 1〜7 と 9。3経路とも `pick(8)` を実行でき、終端 `n = 8` に達すること |

C の `terminal` と `require` を外すと、現行の `verify` は入力の間引きを明示し、`trace` の候補一覧に 8 がないことも分かる。`sim --runs 1000 --steps 1 --seed 7` でも初期状態を含め9状態だった。試行回数だけを増やしても固定候補の外には届かない。[引数生成](../src/verify/machine/mod.rs)と [シミュレーションの準備](../src/verify/machine/sim.rs)は各引数8値・直積64組を上限にしている。これは [`choose` の組み合わせ予算](language.md#proof-policy)とは別の制約である。

### 既存例を使った基準値

| 確認した操作 | 現行の結果 | 今後の比較点 |
|---|---|---|
| `meta verify examples/concurrency/retries.meta --format json` | 10状態・10遷移。`RetriedTwice` の `steps` は4 | `start → crash → start → succeed` を自動抽出。最後は `attempts = 2, job = Done`。ここでの `crash` は宣言された `fault action` |
| 同じ例に `--depth 3` を付けて人間向け出力を確認 | W0541、終了0、5状態・6遷移 | 探索上限で未達。到達不能と断定しない |
| `meta sim examples/concurrency/retries.meta --runs 10 --steps 8 --seed 7` | 42ステップ、`start` 21回、`crash` 13回、`succeed` 8回 | 観測の有無で乱数を消費しない。呼び出し回数と到達した試行数を分ける |
| `meta trace examples/escrow/escrow.meta --steps 'deposit'` | 100 と 2500 が候補。省略時に 100 が選ばれる | 手動入力の既存動作を維持し、保存済み経路の再生は曖昧な前方一致を許さない |
| `meta verify examples/distributed/cache_recovery.meta` | 対称性削減あり、314状態・1,741遷移、2スレッド、クラッシュあり | 抽象化された識別子をそのまま実行可能な手順として出さない |

## 4. 実装順と受け入れ条件

P0 だけで修正版を出せる単位にする。P1 の最初のマイルストーンは PR 1〜5。ITF 連携は独立して出荷できる。各 PR にテストと利用者向けの変更説明を含める。

### P0　判定を信頼できるようにする

#### PR 1　初期状態と1遷移の安全性検査を共有する

- [`verify/machine`](../src/verify/machine/mod.rs) 内に `safety.rs` を切り出す。初期値と型、`invariant` と単純な `always`、次状態の型、該当する `ensure`、グローバル変数が変わったときの `transition` を共通関数にする。評価成功、述語が偽、式の評価に失敗、の3結果を区別する。
- [BFS](../src/verify/machine/explore.rs) と [sim・trace](../src/verify/machine/sim.rs) は同じ関数を呼び、エラーコード、式の位置、対象名、手数を保持する。`matches!(..., Ok(false))` や `unwrap_or(false)` でエラーを落としている `terminal`、`enabled`、`--extend` の分岐も点検する。実行中の経路で評価失敗があれば非ゼロで終了する。
- 探索戦略は各コマンドに残す。`sim` は試行した経路、`trace` は指定した手順を検査する。有限の再生で公平性や活性の証明を主張しない。`sim` の終端での停止と `verify` のデッドロック免除の違いも維持する。

**完了条件**　A・B の結果を固定し、空の手順、初期値の型違反、`ensure` と `transition` の評価失敗、状態不変のステップ、正常な終端を比較テストに加える。BFS の最短反例と既存の診断位置を維持する。

#### PR 2　探索用の入力生成と指定値の実行を分ける

- [ドメイン計算](../src/sema/eval/domains.rs)の `checked_type_domain` を使い、評価失敗と空集合を区別する。引数の組み合わせ生成を共有し、各アクションに完全列挙かサンプルか、打ち切り理由、候補数を持たせる。小さな有限直積は既存の64組以内なら1引数8値を超えてもすべて使う。積はオーバーフローを検査し、大きい積を丸ごと確保しない。
- `trace` の完全指定と後述の厳密再生は、型・精緻化条件に適合する引数を直接評価する。`require`、`await`、`choose` の所属、同時代入の規則は [後続状態生成](../src/verify/machine/explore.rs)と共有する。引数の候補一覧に存在するかどうかで有効性を決めない。完全指定の解析には既存の式パーサを利用する。
- 候補が不完全なとき、合法な遷移を一つ見つければ有効性を示せる。見つからない場合は、可能なら予算内で追加列挙する。判定がつかない場合は `unknown` と原因を返す。`enabled` の否定、デッドロック、未到達アクション、公平性の判定に未確定の結果を渡さない。必要な判定が未確定なら専用の診断で終了2とする。通常の範囲限定検査と区別し、`proof exhaustive` の E0509、予算超過の E0508 を維持する。
- 既存の `verify` で深さ・状態数・入力の制約を記録する仕組みを残す。`sim` も入力が固定サンプルに限られる場合に明示する。候補の変更により同じ seed の結果が変わる場合は変更履歴とトレースの生成器バージョンに記す。[Quint の変更履歴][q-changes]にも値の選択方法と再現性の関係が記録されている。

**完了条件**　C に加え、8・9値、直積64・65組、空の `choose`、真のデッドロック、範囲外の指定値、合法だがサンプル外の値を検査する。予算の引き上げだけで済ませない。不完全な場合に `exhaustive: true` が出ないことを確認する。

### P1　到達経路と反例を保存して再生する

#### PR 3　型付きの記録と厳密再生を先に作る

最初は単一ステップの `step` を持つ機械と明示的な `choose` を対象にする。関係的な `ensure` のみの遷移、並行ステップ、システム由来のクラッシュ、対称性削減後の経路、活性の反例は PR 9 まで未対応と明示する。通常の検証は従来どおり続けられる。

| 提案形式 `meta-trace/v1` の項目 | 契約 |
|---|---|
| `schema`、`source`、`machine`、`req_id` | 形式の版、生成元コマンド、機械、所属要件。名前だけの取り違えを防ぐ |
| `spec_digest`、`tool_version`、`options` | 仕様本体と再帰的な `include` を相対パス順に並べ、パス・内容の長さとバイト列を SHA-256 に渡す。探索条件、必要なら seed・試行番号・生成器版も残す |
| `initial`、`steps[]` | 初期状態と各手の `kind`、`action`、順序付きの引数・選択値、遷移後の状態を型付きで保存。表示用ラベルと内部の辺番号は識別に使わない |
| `outcome` | 完了、目標到達、違反、評価エラーを区別し、該当する目標名・診断コード・失敗位置を持つ。後状態が計算できない失敗には、失敗した操作と理由だけを残す |

- [`Val::to_json`](../src/sema/eval.rs) は SUT との通信用で、リストと集合などが同じ表現になる。保存形式は値に種別を持たせ、列挙型の型名、`Option` の有無、集合、非文字列キーのマップを復元可能にする。64ビット整数と seed は十進文字列を使う。集合・マップは安定順とし、絶対パスや時刻は必須にしない。
- `meta trace --replay FILE` は初期状態から計算し直し、分岐の一意性、選択値、各状態、最後の結果を照合する。保存値でモデルの状態を上書きしない。仕様ハッシュ不一致、未知の版、重複キー、型不一致、過大入力は実行前に拒否する。既存の `--steps`・`--file`・`--extend` と排他にする。
- 完了または目標到達の再現は0、違反の再現や経路の不一致は1、評価不能・形式エラーは2。違反を正しく再現した場合も CI が成功扱いしないよう、照合結果 `matched` と検査結果 `outcome` を分ける。`--file` の既存テキスト形式は残す。
- 保存は明示指定時のみ。ファイルの読み書きとハッシュ計算は CLI 側、値と経路の再評価は `verify`、外部形式への変換は `emit` に置く。`verify` から `lock`、`engine`、`report` へ依存しない。`include` は [意味解析](../src/sema/check.rs)で実際に読んだ内容を記録し、後から再読して異なる版を混ぜない。

**完了条件**　`deposit(amount: 2500)` を 100 と混同しない。`choose` の選択値が違っても最終状態が等しい例、異なる `include`、未知の版、値の改変、整数の両端を往復試験する。記録からコマンドを起動しない。

#### PR 4　BFS の到達経路と安全性の反例を記録する

- [`Explored.parents`](../src/verify/machine/explore.rs) と `path_to` から経路を復元する。到達した最初の状態 ID、違反直前の状態 ID と最後の遷移を保持する。最後の遷移はグラフに入る前に検査で落ちることがある。手数0も正しい経路として扱う。
- `verify --trace-out FILE --machine Worker --goal RetriedTwice` では対象の経路を1件保存する。選択は出力だけに適用し、他の性質や機械の検査を省かない。`--goal` なしなら先頭の対応可能な安全性反例を保存する。診断を優先し、対象なしや未対応を明示する。既存ファイルを暗黙に上書きしない。
- 検証失敗時は [`Compiled.gate`](../src/compile/mod.rs) が得られない。[`Verified`](../src/verify/mod.rs) から CLI まで任意の記録を渡す別の戻り値を追加する。公開 API の既存関数は記録なしのラッパーとして維持する。診断文を再解析しない。`ProofCertificate`、`ReachWitness`、`--format json` の既存キーを維持し、既定出力に巨大な状態列を加えない。
- 目標の結果を `reached`、`not_found_within_bounds`、`unreachable` に分類する。最後の判定には完全探索が必要。`standard`・`critical` で完全探索後の未達は E0541、`prototype` または探索上限での未達は W0541 という [現行規則](diagnostics.md)を維持する。目標を明示した抽出要求でファイルが作れなければ通常の検証結果と別に理由を示し、成功を返さない。

**完了条件**　Worker の4手を自動復元し、深さ3では経路を作らない。`init` で成立する目標、同じ深さの複数経路、初期違反、E0534、E0538、描画上限400状態を超える機械を試す。全探索時の BFS 最短と、制限付き探索で見つけた経路を表示上も区別する。

#### PR 5　`sim` に目標の観測を加える

- `--observe NAME` は既存の `reachable` 名を参照し、初期状態と各遷移後で評価する。最初は1機械・1目標に限定し、不明な名前や同名の重複は開始前に拒否する。`--observe` のみなら全試行で集計し、`--stop-on-hit` を併用したら最初の到達で止める。
- 同一試行で何度到達しても1件。実行した試行数、到達試行数、初到達の手数と試行番号を出す。必要なら `--trace-out` に初到達経路を保存する。同じ状態での違反を優先し、観測式の評価失敗も明示する。観測の追加で乱数列を変えない。
- 集計だけなら0件でも通常の `sim` の合否を維持する。停止条件を要求して未達なら1、名称や評価のエラーは2。観測の割合を Markov SLA の証明に使わない。[Quint の観測テスト][q-properties]、[Rust の初期状態テスト][q-sim-tests]、[探索の進捗テスト][q-search-tests]を比較材料にする。

**完了条件**　初期状態で到達、再訪、最終手で初到達、試行間のリセット、違反との同時成立、未達、未知名を固定 seed で確認する。同じ版・仕様・設定で記録が一致することを確認する。

#### PR 6　ITF は外部ツールへの出力から始める

[TypeScript の形式定義][q-itf]、[Rust の変換][q-rust-itf]、[変換テスト][q-itf-tests]を基準に、`--trace-format itf` で `vars` と初期状態を含む `states` を出力する。`#bigint`、`#set`、`#map`、列挙型と `Option` の写像を文書化する。型を保てない値があれば理由を返して変換を止める。

**完了条件**　最小例を外部の ITF リーダーで読み、状態数と値を照合する。`mbt::actionTaken` と `mbt::nondetPicks` は意味が対応する範囲でのみ出す。任意の ITF から操作を推測するインポートや、Quint の全仕様との互換性は約束しない。相互運用確認が終わるまで実験機能とする。

### P2　回帰テストと実装の検査に接続する

#### PR 7　名前付きシナリオを仕様に残す

[Quint のシナリオ例][q-bank]と[実行テスト][q-test-tests]を参考に、機械内に `scenario` を追加する。以下は [Escrow](../examples/escrow/escrow.meta) に追記する**構文案**。

```meta
scenario DisputeFreezesFunds {
  call deposit(amount: 100)
  expect status == Funded and held == 100
  call dispute()
  reject release()
  expect status == Disputed and held == 100
  call refund()
  expect status == Refunded and held == 0
}
```

- 初期状態から開始し、`call` で遷移、`expect` で現在状態の純粋な Bool 式を評価する。`reject` は型の正しい操作が `require` で拒否され状態が変わらないことを表す。型エラーや評価失敗を正常な拒否に含めない。複数の後状態がある操作は初版で明示的に拒否する。
- [構文](../src/syntax/parser/formal.rs) → [AST](../src/syntax/ast.rs) → [型検査](../src/sema/check.rs) → `verify/machine` → [整形](../src/fmt/mod.rs)の順に通す。既存の Markov `expect`、`req` の `trace`、同名の識別子と衝突しないよう機械内の文脈で解析する。
- `meta verify` と `meta check` では全シナリオを検査する。失敗時は仕様エラーとして行・手数・期待値・実際の状態を返す。`meta trace --scenario NAME` は個別調査用とし、[Quint の選択処理][q-tester-cli]にならい0件を成功扱いしない。シナリオ成功数は証明の網羅性と分けて報告する。
- 厳密再生は元の仕様版を要求するため、修正後も残すテストにはモデル操作と期待値だけを移す。まず手書きに対応し、次に記録から `scenario` の下書きを標準出力に生成する。違反時の誤った状態を自動で正解に固定しない。

**完了条件**　上記の例、誤った残高、拒否されるはずの操作の受理、未定義操作、重複名、整形後の再解析をテストする。シナリオの追加で既存の探索入力や `proof exhaustive` の判定を変えない。

#### PR 8　縮小した失敗を残し、記録済みのログも検査する

1. [`engine/conform.rs`](../src/engine/conform.rs) の `execute_and_verify_trace` を、実装の起動・応答の解釈・モデルとの照合に分ける。`meta-machine/v1` の入出力と合成順で先頭の失敗を報告する規則を維持する。
2. まず `bind json` に限定し、縮小後の要求と応答、元のトレース名、失敗種別、要件・機械・手数を明示指定したファイルに残す。縮小候補が元と同じ種類の違反を再現したか確認する。タイムアウトや壊れた応答を、元の判定違反の再現として採用しない。通常の agent 出力には保存先と失敗箇所だけを添える。
3. `meta trace --validate-log FILE` で、既存プロトコルの要求と応答を包んだ記録をオフライン照合する。[重複キー検出](../src/engine/json_check.rs)を利用し、初期値、ステップ数、各引数、受理・拒否、状態、精緻化型、`ensure`、不変条件を調べる。完全な初期状態からのログを対象にし、途中からのログや情報が足りない記録は理由を付けて対象外にする。
4. モデル再生で特定の `choose` を再現することと、実装が許された後状態のいずれかを返すことを区別する。実装送信用には [`Mode::Atomic`](../src/verify/machine/mod.rs) に対応する呼び出しだけを使う。並行ステップやノードクラッシュを勝手に1回の実装呼び出しに変換しない。

**完了条件**　`ESCROW_BUG=1 meta check examples/escrow/escrow.meta` の縮小済み失敗を保存し、Python を起動しないログ検査で同じ違反を報告する。正常版、正しい拒否、拒否中の状態変更、別の合法な `choose`、欠損や重複キーも試す。生のログには実データが含まれ得るため、既定ではディスク、MCP、CI 成果物に出さない。

### P3　条件が整った機能から広げる

| 作業 | 着手条件と実装案 | 出荷の判定 |
|---|---|---|
| PR 9a 並行・関係的遷移 | PR 3〜5 完了後。`EdgeKind`、ステップ位置、スレッドの起動順と局所値、選択値、クラッシュ種別を記録。関係的遷移は後状態の型と事後条件を再評価する | [在庫](../examples/concurrency/inventory.meta)で同名・同引数の並行実行を区別し、別スレッドへの誤適用を拒否する |
| PR 9b 対称性と活性 | [正規化](../src/verify/symmetry.rs)で採用した置換を追跡して具体名に戻す。[`Lasso`](../src/verify/liveness.rs)の導入経路、ループ入口、周期、停止状態での無限反復を保持する | [キャッシュ復旧](../examples/distributed/cache_recovery.meta)の具体状態で経路を再計算する。`retries.meta` の `fault` を外した反例では周期が閉じ、[公平性の仮定](../src/verify/machine/live.rs)を再確認できる。確認できない例は閲覧専用と明示 |
| PR 10 エディタとエージェント | PR 5 後。`include` 元のファイルと位置を保持し、定義移動・参照検索を追加する。診断は文書版を照合し、古い結果を破棄。[Workbench](../src/serve/workbench.rs) では保存済み経路の差分を表示 | 編集競合、別ファイルの同名定義、日本語を含む位置、描画上限超過を試験する。[MCP](../src/mcp.rs)に公開する場合は CLI を呼ぶ。既存の [Skills](../src/skills.rs) に観測・再生の手順を追加し、[Quint のガイド構成][q-skills]を参考にする |
| PR 11 探索コスト | 大きな入力で固定候補や `choose` 展開の負荷を計測した後。遅延列挙、明示的な乱択モード、上限付きの複数トレース保存を個別に評価 | 小さい有限機械で全列挙と比較。重み付き分布、同一 seed の決定性、空集合と予算超過を確認。`sim` の改善を [Markov 解析](../src/verify/markov/mod.rs)に流用しない |

## 5. リリース前の確認

### 最初のマイルストーンの操作例

以下は PR 5 完了時に通す**将来の CLI 例**。`meta verify` はモデル全体を検証し、`meta trace` は保存した具体的な経路を再評価する。

```sh
spec=examples/concurrency/retries.meta
meta verify "$spec" --machine Worker --goal RetriedTwice --trace-out worker.trace.json
meta trace "$spec" --replay worker.trace.json

meta sim "$spec" --machine Worker --runs 100 --steps 8 --seed 7 \
  --observe RetriedTwice --stop-on-hit --trace-out worker-sim.trace.json
meta trace "$spec" --replay worker-sim.trace.json
```

両経路の最後は `job == Done and attempts == 2`。BFS は4手を期待し、シミュレーションは到達と再現を確認する。`--depth 3` での抽出、ファイル改変、古い仕様への再生は非ゼロで終わることも試す。

### 各 PR のチェックリスト

- [ ] [`tests/formal.rs`](../tests/formal.rs) と [`tests/cli.rs`](../tests/cli.rs) で、終了コード、診断コード、手数、状態、JSON の既存キーを検査する。小さい機械では到達可能な各辺を再生して BFS の後状態と比較する。失敗した仕様からも記録を取得できることを確認する。
- [ ] `proof exhaustive` を有効にした [リリース判定例](../examples/release/gate.meta)、`--depth`・`--max-states` の上限、入力サンプル、予算ちょうどと1件超過を再確認する。探索による発見、有限範囲での検査、完全な証明、実装テストの件数を別々に表示する。
- [ ] 記録なしの通常実行で全探索経路を複製しない。Escrow、Worker、ReplicatedCache と400状態超のテストで、変更前後の状態数・遷移数・経過時間の中央値・ピークメモリを同じマシンとビルド設定で比較する。判定の差には説明と回帰テストを付ける。
- [ ] [診断一覧](diagnostics.md)、[言語仕様](language.md)、[エージェント向け手順](agents.md)、日英 README、組み込みヘルプ、実行例を該当 PR で更新する。新しい構文には整形とエディタのテストも付ける。
- [ ] [貢献手順](../CONTRIBUTING.md)に従って Rust ソース変更時に `meta index plan` と `meta index set` で `meta.index` を更新する。`tests/**`、`gate.meta`、ロック対象の変更は PR で明示し、保護対象に変更があればメンテナーのロック更新後にゲートを再実行する。
- [ ] Rust 1.88 以上で `cargo build --locked` と `target/debug/meta check gate.meta --base origin/main --format agent` を実行する。公平性や TLA+ 出力を変更した場合は [既存の比較手順](../CONTRIBUTING.md#validating-the-exporters) と [Quint の検証例][q-verification]を参考に境界事例を確認する。外部ツールを通常のゲートに追加しない。

### 導入を保留する条件

- 値やスレッドを一意に復元できない形式では、対応範囲を狭めて公開する。未対応の変換だけを停止し、通常の `verify` と `check` は利用可能に保つ。
- 新しい構文は、CLI と記録ファイルによる再現が安定してから追加する。シナリオを見送っても PR 1〜6 は単独で利用できる。
- 無制限整数、多相型、モジュールのインスタンス化、探索対象を削る状態制約、外部 SMT・Lean 証明の取り込みは別の設計判断とする。型の互換性、探索の完全性、信頼する検証器が変わるため、それぞれ必要な実例と既存の保証を維持する方法を先に示す。

[q-rev]: https://github.com/quint-co/quint/tree/18a709556058137f54f94033e0580757aa9138a8
[q-package]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/package.json
[q-changes]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/CHANGELOG.md
[q-license]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/LICENSE
[q-analyzer]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/src/quintAnalyzer.ts#L108-L120
[q-updates]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/src/effects/MultipleUpdatesChecker.ts
[q-nondet]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/src/effects/NondetChecker.ts
[q-lang]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/docs/content/docs/lang.md
[q-2pc]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/examples/classic/distributed/TwoPhaseCommit/two_phase_commit.qnt#L130-L189
[q-sim]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/evaluator/src/simulator.rs#L212-L280
[q-search]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/src/observationSearch.ts
[q-picker]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/evaluator/src/picker.rs
[q-quality]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/evaluator/src/trace_quality.rs
[q-itf]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/src/itf.ts#L16-L58
[q-storage]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/evaluator/src/storage.rs
[q-bank]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/examples/cosmos/bank/bankTest.qnt#L71-L115
[q-test]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/evaluator/src/tester.rs
[q-mbt]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/docs/content/docs/model-based-testing.mdx
[q-cli]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/src/cli.ts
[q-verify]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/src/verify.ts
[q-lean]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/lean/README.md
[q-lsp]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/vscode/quint-vscode/server/src/server.ts#L84-L105
[q-worker]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/vscode/quint-vscode/server/src/workerPipeline.ts
[q-properties]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/integration-tests/properties.md
[q-ci]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/.github/workflows/integration-tests.yml
[q-sim-tests]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/evaluator/tests/simulator_tests.rs
[q-itf-tests]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/test/itf.test.ts
[q-test-tests]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/integration-tests/runtime/rust/test.md
[q-rust-itf]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/evaluator/src/itf.rs
[q-search-tests]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/test/observationSearch.test.ts
[q-tester-cli]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/src/cliCommands.ts#L359-L391
[q-verification]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/quint/integration-tests/verification.md
[q-skills]: https://github.com/quint-co/quint/blob/18a709556058137f54f94033e0580757aa9138a8/skills/README.md

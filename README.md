<p align="center"><img src="assets/xyview.png" width="96" height="96" alt="XYViewのアイコン"></p>
<h1 align="center">XYView</h1>
<p align="center"><strong>大量の写真をすばやく見渡せる、Windows向け写真・動画ブラウザー</strong></p>
<p align="center">
  <a href="https://github.com/hiromura16/XYView/releases/tag/v0.1.2">Windows版 v0.1.2</a> ·
  <a href="docs/guide.md">操作ガイド</a> ·
  <a href="docs/build.md">ビルド</a> ·
  <a href="docs/performance.md">パフォーマンス</a> ·
  <a href="CHANGELOG.md">更新履歴</a>
</p>
<p align="center"><a href="https://github.com/hiromura16/XYView/actions/workflows/windows.yml"><img alt="Windows CI" src="https://github.com/hiromura16/XYView/actions/workflows/windows.yml/badge.svg"></a></p>

<figure>
  <img src="docs/screenshots/gallery.png" alt="XYViewのフォルダツリー、サムネイル一覧、プレビューパネル">
  <figcaption>フォルダツリーとサムネイル一覧。画像は掲載用に作成したサンプルです。</figcaption>
</figure>

## XYViewでできること

| やりたいこと | 操作 |
| --- | --- |
| フォルダを行き来して写真を探す | 左のツリーからローカル・ネットワーク上のフォルダを開く。サムネイルはメモリとストレージにキャッシュ |
| 全画面やウィンドウで写真と動画を続けて見る | **Space** でスライドショー。初期設定はランダム順。再生中に順番・間隔・動画の音量を調整 |
| 写真を大きく見て、隣のファイルへ進む | ダブルクリックでビューアー。ホイールで前後、**Ctrl＋ホイール**で拡大縮小。ダブルクリックで一覧に戻る |
| 写真の選別や整理を進める | ドラッグで範囲選択。別のフォルダにドロップして移動・コピー。同名ファイルがある場合は操作を選択 |
| 作業に合わせて画面を整える | 密着グリッドやサムネイルのサイズを切り替え。ツリー、プレビュー、情報パネルの配置・表示やショートカットを設定 |

## 最初の操作

1. [Windows版ZIP](https://github.com/hiromura16/XYView/releases/tag/v0.1.2)を展開するか、[ソースをビルド](docs/build.md)して `xyview.exe` を起動します。画像ファイルを引数に渡すと、ミニマルなビューアーで開きます。
2. 左のツリーで写真フォルダを選びます。サブフォルダの写真をまとめて扱う場合は、サブフォルダ内を含める表示に切り替えます。
3. **Space** でスライドショー、**Esc** で一覧に戻ります。アプリ内の **F1** で操作や設定を検索できます。

動画再生とカメラRAWの処理には外部ランタイムが必要です。依存関係と配置方法は[ビルドガイド](docs/build.md)にまとめています。

## 大量フォルダでの計測

100,002ファイルを含むフォルダで、既存のストレージキャッシュを使った3回の計測では、最初のサムネイル9枚がそろうまでの中央値が **30 ms**、スライドショー開始から最初の写真までは **14 ms** でした。計測条件と初回読み込み時の結果は[パフォーマンス記録](docs/performance.md)を参照してください。

## 関連資料

- [操作ガイド](docs/guide.md)
- [ビルドと外部ランタイム](docs/build.md)
- [更新履歴](CHANGELOG.md)
- [不具合・機能要望の報告](https://github.com/hiromura16/XYView/issues/new/choose)

XYView本体のライセンスは未指定です。依存ライブラリのライセンスは[同梱の通知](licenses/)および各配布元を参照してください。

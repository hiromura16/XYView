# XYView for Stream Deck

XYView 0.1.2-beta.1以降と、Windows版Stream Deck 7.1以降で使えます。

1. `.streamDeckPlugin` を開いてインストールします。
2. XYViewの **機能設定 → Stream Deck → Stream DeckからXYViewを操作** をオンにし、設定画面を閉じます。初期状態はオフです。
3. Stream Deckのアクション一覧で **XYView** を探して、使いたい操作をキーにドラッグします。

| キー | 動作 |
| --- | --- |
| 前へ／次へ | 一覧では選択を移動し、ビューアーとスライドショーでは前後の写真・動画を表示します。 |
| 再生 | XYViewのスライドショー設定で開始します。読み込み中でもワンボタンで開始予約できます。 |
| 停止 | スライドショーを終了して一覧へ戻ります。開始待ちの場合は予約を取り消します。 |
| 星評価 | 表示中または選択した写真・動画を評価します。各キーで星0〜5を選び、0で評価を解除します。 |
| 仕分け | 表示中のファイル、または一覧で選択したファイルを指定フォルダへ移動します。キーごとに移動先と表示名を設定できます。空欄ならXYViewの「レビューで仕分け」に登録した移動先を使います。 |
| 削除 | 表示中または選択したファイルに、XYViewのDeleteと同じ操作を行います。削除先と確認の有無はXYViewの設定に従います。 |

XYViewが背面にあっても同じように操作できます。複数のXYViewを開いた場合は、操作するウィンドウだけ連携をオンにしてください。仕分けと削除を受け付けた後、処理結果や同名ファイルによるエラーはXYViewに表示されます。

## 開発用ビルド

```powershell
npm ci
npm run build
npm run validate
npm run pack
```

プラグインはElgatoのSDKを使用しています。[公式のパッケージング手順](https://docs.elgato.com/streamdeck/sdk/introduction/distribution/)

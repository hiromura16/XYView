# Windows x64でビルドする

## 必要なもの

- x64版Windows
- [Rust](https://rustup.rs/) の安定版（`x86_64-pc-windows-msvc`）とCargo
- C++デスクトップ開発ツールとWindows SDK。[Visual Studio Build Tools](https://visualstudio.microsoft.com/downloads/)から導入できます。Windows SDKのリソースコンパイラーは実行ファイルのアイコンに使います。

「Developer PowerShell for VS」でリポジトリのルートを開き、以下を実行します。

```powershell
cargo build --release --locked
.\target\release\xyview.exe
```

画像ファイルを開く場合は、`xyview.exe` の後に画像のパスを指定します。フォルダを指定すると一覧表示で起動します。

## 外部ランタイム

使いたい機能に応じて、ビルド後の `xyview.exe` と同じフォルダに対応するx64ランタイムを配置します。

| 機能 | ファイル | 配布元 |
| --- | --- | --- |
| 動画再生 | `libmpv-2.dll` | [mpvのWindowsビルド](https://github.com/shinchiro/mpv-winbuild-cmake/releases) |
| カメラRAW | `libraw.dll` | [LibRaw](https://www.libraw.org/download) |
| メタデータ操作 | `exiftool.exe` と配布物の `exiftool_files` | [ExifTool](https://exiftool.org/install.html) |
| JPEGロスレス変換 | `jpegtran.exe` と配布物が要求するDLL | [libjpeg-turbo](https://github.com/libjpeg-turbo/libjpeg-turbo/releases) |

0.1.1の配布テストで使用したバージョンはLibRaw 0.22.3、ExifTool 13.65、libjpeg-turbo 3.2.1です。ランタイムを再配布する場合は、各配布元のライセンスと通知を確認してください。

## 検証

```powershell
cargo fmt --all -- --check
cargo test --release --locked --features qa --bin xyview
```

GitHub ActionsはWindows上で整形を確認し、配布版と同じリリースプロファイルでテストとビルドを実行します。画面を描画しないテストも、このプロファイルで実行します。実機での操作や追加のメディアを使う検証は別途実行します。

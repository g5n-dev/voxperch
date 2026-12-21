# VoxPerch · Android

适用于 Android 13（API 33）及以上的手机或平板。主界面与桌面版共用 Vue 构建产物。应用从 APK 读取网页和背景，禁止外部导航及远程网页访问原生接口。

## 开始使用

1. 在前台打开应用，选择「麦克风」和实际说话语言。首次打开只检查本机语音和翻译资源。
2. 例如日语缺包时，点击语音包下载按钮。系统支持直接安装时会提交请求，否则打开语音输入设置，供你选择离线服务及语言包。返回应用后会重新查询。厂商服务可能不提供离线日语，请以本机显示为准。
3. 需要翻译时，应用会优先使用 Android 系统已安装的对应翻译能力。缺失时，可以点击下载 Google ML Kit 的离线翻译包。日语和简体中文互译可能需要两个语言包，建议在 Wi-Fi 环境下操作。如果只要原文，可以选择同一语言或关闭翻译。
4. 点「开始字幕」后授予麦克风权限。应用切到后台时会停止采集。长时间停顿后，应用自动重新开启下一段本机识别。
5. 当前会话记录可导出 TXT。文件保存位置由 Android 系统文件选择器决定。退出前请导出需要保留的内容。

## 纪要与日程

Android 版在设备上按关键词提取讨论要点和待办，未集成生成式摘要模型。纪要随本次应用会话保留。查看纪要不会请求日历权限。

核对标题和起止时间后，点击日程按钮。设备支持时，应用使用 [Android 日历新建事件界面](https://developer.android.com/identity/providers/calendar-provider#intents) 打开预填的草稿，是否保存由你在日历中决定。若设备没有日历编辑器，会尝试通过系统文件选择器导出 .ics 文件。应用不会自行写入事件或启动导入。

Android 版仅提供应用内字幕和前台麦克风输入。系统识别服务可能忽略外部音频并自行打开麦克风。为避免采集到意料之外的声音，本版明确拒绝系统声源请求。详情见 [Android 的 EXTRA_AUDIO_SOURCE 说明](https://developer.android.com/reference/android/speech/RecognizerIntent#EXTRA_AUDIO_SOURCE)。

本版只创建[设备端语音识别器](https://developer.android.com/reference/android/speech/SpeechRecognizer#createOnDeviceSpeechRecognizer(android.content.Context))，设备缺少本机服务时不降级到在线识别。部分厂商不能报告已安装语音包，应用会在开始时再次检查。翻译先查询 [Android 本机翻译](https://developer.android.com/reference/android/view/translation/TranslationManager#getOnDeviceTranslationCapabilities(int,int))，再检查 [ML Kit 离线模型](https://developers.google.com/ml-kit/language/translation/android)。模型安装需要网络，应用不会在检查资源或开始字幕时自动提交下载。

## 从源码构建

需要 Node、pnpm、JDK 17、Android SDK 35 和对应的构建工具。用 Android Studio 打开本目录，或在项目根目录执行以下命令。

```sh
pnpm install --frozen-lockfile
pnpm build:portable
cd ports/android
./gradlew testDebugUnitTest assembleDebug
```

Windows 请使用 gradlew.bat。Android Gradle 插件直接把项目根目录的 dist-portable 打包为 APK 资源，入口为 index.html。默认调试包输出到 app/build/outputs/apk/debug/app-debug.apk。调试签名适合本机试用，发布时需独立配置正式签名。

## 验证范围

- 在未授予麦克风权限的设备上切换日语，观察语音包和翻译包各自的状态。仅查看资源不能开麦或触发下载。
- 在网络可用时手动下载缺少的包，等待安装完成，随后断网验证普通话、日语和英语识别及翻译。
- 在录音时切到后台，确认麦克风停止。返回后由用户重新开始。
- 选择「字幕历史」并导出 TXT，核对系统文档选择器中的保存结果。
- 使用测试内容核对日历草稿的标题和时间，并在日历中取消。无日历的设备可测试 ICS 保存和取消。

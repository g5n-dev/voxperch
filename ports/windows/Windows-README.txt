VoxPerch · Windows x64

请完整解压后双击 VoxPerch.exe。请保留同目录下的 wwwroot、runtimes 和 DLL 文件。
应用包含 .NET 10 运行时。界面需要 Microsoft Edge WebView2 Runtime。
如电脑缺少 WebView2，请从微软下载并安装 Evergreen Runtime。
https://developer.microsoft.com/microsoft-edge/webview2/

先试原文字幕

1. 选择「系统声音」后播放一段音频。该模式读取 Windows 默认播放设备，未选择麦克风时不会采集麦克风。
2. 将原声语言设为实际说话的语言，例如「日语」。原文识别使用系统本机听写。
3. 若缺少语音识别包，在应用中打开语言设置。添加「日本語」后打开「语言选项」，安装「语音识别」。安装后重新打开应用。单独安装显示语言或朗读语音不一定能提供听写。
4. 若仍不可用，当前 Windows 可能没有该语言的 Microsoft 桌面听写引擎。应用不会自动切换到云端识别。
5. 运行期间若更换了扬声器或耳机，请先停止再重新开始。切换为麦克风时，请确认系统允许桌面应用访问麦克风。

本机翻译

按应用中的语言资源提示下载。翻译模型不会随本压缩包自动安装。
如果加载本机翻译时报运行库缺失，请安装微软 Visual C++ x64 运行库，再重新打开 VoxPerch。
https://aka.ms/vs/17/release/vc_redist.x64.exe

Windows 自带的桌面听写只负责语音识别。需要翻译时，优先使用当前设备能提供的离线资源。
如果应用提示下载 Qwen2.5 翻译模型，此操作会连接 Hugging Face 下载约 1.12 GB 的官方模型。
如下载中断，可再次点击继续。也可以将以下官方文件放入指定文件夹，应用会核对文件大小和 SHA-256。
%LOCALAPPDATA%\VoxPerch\Translation\qwen2.5-1.5b-instruct-q4_k_m.gguf
https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/91cad51170dc346986eccefdc2dd33a9da36ead9/qwen2.5-1.5b-instruct-q4_k_m.gguf

历史与导出

字幕记录只保留在当前应用会话中。关闭窗口前，可从「字幕历史」选择「导出 TXT」，在系统弹窗指定位置。
TXT 包含全部当前会话内保留的字幕，搜索时导出范围也一样。试用前请避免播放不希望被转写的声音。

纪要与日程

整理纪要优先复用本机已安装且通过校验的 Qwen 翻译模型，不会另外下载模型。较长的字幕先提取关键句。未安装模型、生成超时或没有可用要点和待办时，应用保留原文摘录。生成中开启实时翻译，会优先把模型用于翻译。请核对人名、日期和待办，退出前保存所需内容。

在日程草稿中核对标题和时间，点击导出后选择 .ics 文件保存位置。需要加入日历时，请自行在日历应用中打开并确认导入。取消保存不会创建日程。

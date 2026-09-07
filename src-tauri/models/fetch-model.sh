#!/bin/sh
# 获取内置翻译模型 qwen2.5:1.5b Q4_K_M GGUF（~986MB）到本目录。
# 用法：sh fetch-model.sh
# 源：HuggingFace bartowski/Qwen2.5-1.5B-Instruct-GGUF（Apache-2.0）
# 校验：SHA256 = 1adf0b11065d8ad2e8123ea110d1ec956dab4ab038eab665614adba04b6c3370
set -e

DIR="$(cd "$(dirname "$0")" && pwd)"
TARGET="$DIR/qwen2.5-1.5b-q4_k_m.gguf"
URL="https://huggingface.co/bartowski/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/Qwen2.5-1.5B-Instruct-Q4_K_M.gguf"
SHA256="1adf0b11065d8ad2e8123ea110d1ec956dab4ab038eab665614adba04b6c3370"

if [ -f "$TARGET" ]; then
  echo "已存在 $TARGET，跳过下载"
else
  echo "下载中（~986MB，支持断点续传）…"
  curl -L -C - -o "$TARGET.part" "$URL"
  mv "$TARGET.part" "$TARGET"
fi

echo "校验 SHA256…"
ACTUAL=$(shasum -a 256 "$TARGET" | awk '{print $1}')
if [ "$ACTUAL" != "$SHA256" ]; then
  echo "校验失败：$ACTUAL != $SHA256" >&2
  exit 1
fi
echo "OK: $TARGET"

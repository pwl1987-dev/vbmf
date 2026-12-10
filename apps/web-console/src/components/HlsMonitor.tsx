/**
 * WCO-01B 监看窗（D2：hls.js 为前端唯一新依赖）。播同源 /hls/index.m3u8 ——
 * 语义 = 近实时 HLS（~6–10s 延迟）；广播级监看仍由 Mini Monitor 承担。
 * E-42 预览流未实现：数据源 = HLS 会话产物，E-42 落地时只换 src。
 * Safari 原生 HLS 对该流实测黑屏（2026-11-27 BMD）→ 不做 native 兜底。
 */
import type * as React from "react";
import { useEffect, useRef, useState } from "react";
import HlsModule from "hls.js";

export const HLS_PLAYLIST_PATH = "/hls/index.m3u8";

// NodeNext 把 hls.js 的 CJS 形态 d.ts 的 `export default` 解析成命名空间包裹；
// vite/vitest 运行时打包的是 hls.mjs（default 导出 = Hls 类本体，见 dist/hls.mjs 尾部）。
// shortcut: 只声明本组件用到的 API 面, 升级 hls.js 时在此收口。
interface HlsErrorData {
  type?: string;
  details?: string;
  fatal?: boolean;
}
interface HlsLike {
  loadSource(url: string): void;
  attachMedia(el: HTMLVideoElement): void;
  on(event: string, callback: (event: string, data: HlsErrorData) => void): void;
  destroy(): void;
}
type HlsCtor = { isSupported(): boolean; new (cfg?: { liveDurationInfinity?: boolean }): HlsLike };
const Hls = HlsModule as unknown as HlsCtor;

export function HlsMonitor({
  playing,
  onFatalError,
}: {
  playing: boolean;
  onFatalError?: (message: string) => void;
}): React.JSX.Element {
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!playing) {
      setError(null);
      return;
    }
    const video = videoRef.current;
    const fail = (message: string): void => {
      setError(message);
      onFatalError?.(message);
    };
    if (video === null) {
      fail("HLS 播放器未挂载");
      return;
    }
    if (!Hls.isSupported()) {
      // 不再静默返回裸黑屏：不支持的浏览器必须显式告警（父层同时降级 ON AIR）。
      fail("当前浏览器不支持 HLS 播放");
      return;
    }
    const hls = new Hls({ liveDurationInfinity: true });
    // 静默黑屏根因：hls.js 播放失败默认不抛不报。订阅 ERROR（hls.js Events.ERROR
    // 常量值 = "hlsError"），fatal 即显式呈现，绝不再用黑屏假装在播。
    hls.on("hlsError", (_event, data) => {
      if (data.fatal === true) {
        fail(`HLS 播放失败：${data.type ?? "unknown"} / ${data.details ?? "fatal"}`);
      }
    });
    hls.loadSource(HLS_PLAYLIST_PATH);
    hls.attachMedia(video);
    return () => hls.destroy();
  }, [playing, onFatalError]);
  if (!playing) {
    return <div className="dash-player dash-player-idle">▢</div>;
  }
  return (
    <>
      <video ref={videoRef} className="dash-player" controls autoPlay muted playsInline />
      {error !== null ? (
        <div className="dash-player-error" role="alert">
          ⚠ {error}
        </div>
      ) : null}
    </>
  );
}

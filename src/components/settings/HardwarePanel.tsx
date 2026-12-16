import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { currentLang, useT, type T } from "../../i18n";
import { memoryBracket } from "../../lib/modelGuide";

interface HardwareReport {
  os: string;
  arch: string;
  cpu: string;
  cores: number;
  total_ram_bytes: number;
  available_ram_bytes: number;
  gpus: string[];
}

const GB = 1024 ** 3;

function gb(bytes: number) {
  return `${(bytes / GB).toLocaleString(currentLang(), { maximumFractionDigits: 1, minimumFractionDigits: 1 })} GB`;
}

function sizeGuide(t: T, totalBytes: number) {
  return t(`settings.hw.guide.${memoryBracket(totalBytes)}`);
}

export function HardwarePanel() {
  const t = useT();
  const [report, setReport] = useState<HardwareReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  async function load() {
    setLoading(true);
    setError(null);
    try {
      setReport(await invoke<HardwareReport>("get_hardware"));
    } catch (err) {
      setError(`${err}`);
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    load();
  }, []);

  if (error) {
    return (
      <div className="settings-section">
        <h3>{t("settings.hw.title")}</h3>
        <div className="settings-warning">{t("settings.hw.readFailed", { error })}</div>
      </div>
    );
  }
  if (!report) {
    return (
      <div className="settings-section">
        <h3>{t("settings.hw.title")}</h3>
        <p className="settings-hint">{t("settings.hw.reading")}</p>
      </div>
    );
  }

  const used = report.total_ram_bytes - report.available_ram_bytes;
  const usedPct = report.total_ram_bytes ? Math.round((used / report.total_ram_bytes) * 100) : 0;

  return (
    <div className="settings-section">
      <div className="settings-section-head">
        <h3>{t("settings.hw.title")}</h3>
        <button className="btn-sm" onClick={load} disabled={loading}>
          {loading ? t("settings.hw.refreshing") : t("settings.hw.refresh")}
        </button>
      </div>
      <p className="settings-hint">{t("settings.hw.hint")}</p>

      <div className="hw-grid">
        <div className="hw-label">{t("settings.hw.system")}</div>
        <div>{report.os} ({report.arch})</div>

        <div className="hw-label">{t("settings.hw.processor")}</div>
        <div>
          {report.cpu || t("settings.hw.unknown")}
          {report.cores > 0 && <span className="hw-sub"> · {t("settings.hw.cores", { count: report.cores })}</span>}
        </div>

        <div className="hw-label">{t("settings.hw.memory")}</div>
        <div>
          {gb(report.total_ram_bytes)}
          <span className="hw-sub"> · {t("settings.hw.freeNow", { amount: gb(report.available_ram_bytes) })}</span>
          <div className="hw-bar" aria-label={t("settings.hw.memoryInUse", { percent: usedPct })}>
            <div className="hw-bar-fill" style={{ width: `${usedPct}%` }} />
          </div>
        </div>

        <div className="hw-label">{t("settings.hw.graphics")}</div>
        <div>
          {report.gpus.length > 0
            ? report.gpus.map((g) => <div key={g}>{g}</div>)
            : <span className="hw-sub">{t("settings.hw.noGpu")}</span>}
        </div>
      </div>

      <div className="hw-guide">{sizeGuide(t, report.total_ram_bytes)}</div>
    </div>
  );
}

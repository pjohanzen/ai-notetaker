import { useEffect, useRef, useState } from "react";
import { copyToClipboard } from "../lib/clipboard";
import { useAppStore } from "../stores/appStore";

const COPY_FAILED = "Could not copy the notice to the clipboard.";

interface CopyNoticeButtonProps {
  label: string;
  title?: string;
  className: string;
  /** "notice" where there is no room beside the button, such as the top bar. */
  errorIn: "alert" | "notice";
}

/** Copies the disclosure notice. The app never sends or pastes it anywhere itself. */
export function CopyNoticeButton({ label, title, className, errorIn }: CopyNoticeButtonProps) {
  const notice = useAppStore((s) => s.settings?.disclosure_notice ?? "");
  const announce = useAppStore((s) => s.announce);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const timerRef = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    },
    [],
  );

  const copy = async () => {
    setError(null);
    if (!(await copyToClipboard(notice))) {
      setCopied(false);
      if (errorIn === "alert") setError(COPY_FAILED);
      else useAppStore.setState({ noticeError: COPY_FAILED });
      return;
    }
    setCopied(true);
    announce("Copied");
    if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    timerRef.current = window.setTimeout(() => {
      setCopied(false);
      timerRef.current = null;
    }, 2000);
  };

  const button = (
    <button
      type="button"
      title={title}
      disabled={!notice.trim()}
      onClick={() => void copy()}
      className={className}
    >
      {copied ? "Copied" : label}
    </button>
  );

  if (errorIn === "notice") return button;
  return (
    <>
      {button}
      {error ? (
        <p className="w-full text-xs text-record" role="alert">
          {error}
        </p>
      ) : null}
    </>
  );
}

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useRef, useState, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useFocusTrap } from "./useFocusTrap";

function TrapDialog({ onClose, children }: { onClose: () => void; children?: ReactNode }) {
  const panelRef = useRef<HTMLDivElement>(null);
  useFocusTrap(panelRef, true, onClose);
  return (
    <div ref={panelRef} role="dialog" tabIndex={-1}>
      <button type="button">First</button>
      <button type="button">Last</button>
      {children}
    </div>
  );
}

afterEach(() => cleanup());

describe("useFocusTrap", () => {
  it("does not steal focus back to the first button while typing with an inline onClose", () => {
    function InlineCloseTypingDialog() {
      const [text, setText] = useState("");
      return (
        <TrapDialog onClose={() => setText("")}>
          <input
            aria-label="Notes"
            value={text}
            onChange={(event) => setText(event.target.value)}
          />
        </TrapDialog>
      );
    }

    render(<InlineCloseTypingDialog />);
    const first = screen.getByRole("button", { name: "First" });
    const input = screen.getByLabelText("Notes");
    expect(document.activeElement).toBe(first);

    input.focus();
    fireEvent.change(input, { target: { value: "hello" } });
    expect((input as HTMLInputElement).value).toBe("hello");
    expect(document.activeElement).toBe(input);

    fireEvent.change(input, { target: { value: "hello world" } });
    expect((input as HTMLInputElement).value).toBe("hello world");
    expect(document.activeElement).toBe(input);
    expect(document.activeElement).not.toBe(first);
  });

  it("calls the latest onClose callback on Escape after re-renders", () => {
    const onClose = vi.fn();

    function LatestCloseDialog() {
      const [count, setCount] = useState(0);
      return (
        <TrapDialog onClose={() => onClose(count)}>
          <button type="button" onClick={() => setCount((n) => n + 1)}>
            Increment
          </button>
          <span data-testid="count">{count}</span>
        </TrapDialog>
      );
    }

    render(<LatestCloseDialog />);
    const increment = screen.getByRole("button", { name: "Increment" });
    fireEvent.click(increment);
    fireEvent.click(increment);
    expect(screen.getByTestId("count").textContent).toBe("2");

    fireEvent.keyDown(document, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledWith(2);
  });

  it("wraps Tab and Shift+Tab between the last and first focusable elements", () => {
    render(<TrapDialog onClose={() => {}} />);
    const first = screen.getByRole("button", { name: "First" });
    const last = screen.getByRole("button", { name: "Last" });
    expect(document.activeElement).toBe(first);

    last.focus();
    fireEvent.keyDown(document, { key: "Tab" });
    expect(document.activeElement).toBe(first);

    fireEvent.keyDown(document, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(last);
  });

  it("restores focus to the element focused before the dialog opened", () => {
    function OpenCloseDialog() {
      const [open, setOpen] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setOpen(true)}>
            Open dialog
          </button>
          {open ? (
            <TrapDialog onClose={() => setOpen(false)}>
              <button type="button" onClick={() => setOpen(false)}>
                Done
              </button>
            </TrapDialog>
          ) : null}
        </>
      );
    }

    render(<OpenCloseDialog />);
    const trigger = screen.getByRole("button", { name: "Open dialog" });
    trigger.focus();
    fireEvent.click(trigger);

    const dialog = screen.getByRole("dialog");
    expect(document.activeElement).not.toBe(trigger);
    expect(dialog.contains(document.activeElement)).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });
});

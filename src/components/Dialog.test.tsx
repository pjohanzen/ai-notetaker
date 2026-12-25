import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Dialog } from "./Dialog";

afterEach(() => cleanup());

function renderDialog(overrides: Partial<Parameters<typeof Dialog>[0]> = {}) {
  const onClose = overrides.onClose ?? vi.fn();
  const props: Parameters<typeof Dialog>[0] = {
    title: "Test dialog",
    onClose,
    children: <p>Dialog body</p>,
    ...overrides,
  };
  return { onClose, ...render(<Dialog {...props} />) };
}

describe("Dialog", () => {
  it("exposes dialog semantics and links labels to the title and description", () => {
    renderDialog({ title: "Edit notes", description: "Update your notes below." });

    const dialog = screen.getByRole("dialog");
    expect(dialog.getAttribute("aria-modal")).toBe("true");

    const title = screen.getByRole("heading", { name: "Edit notes" });
    expect(dialog.getAttribute("aria-labelledby")).toBe(title.id);

    const description = screen.getByText("Update your notes below.");
    expect(dialog.getAttribute("aria-describedby")).toBe(description.id);
  });

  it("omits aria-describedby when no description is provided", () => {
    renderDialog({ title: "No description" });

    const dialog = screen.getByRole("dialog");
    expect(dialog.getAttribute("aria-describedby")).toBeNull();
  });

  it("renders a flex-col panel with shrink-0 header, scrollable body, and optional footer", () => {
    const { rerender } = render(
      <Dialog title="Layout" onClose={() => {}} footer={<button type="button">Save</button>}>
        <div data-testid="body-content">Body</div>
      </Dialog>,
    );

    const dialog = screen.getByRole("dialog");
    expect(dialog.className).toContain("flex-col");
    expect(dialog.className).toContain("overflow-hidden");

    const closeButton = screen.getByRole("button", { name: "Close dialog" });
    expect(closeButton.textContent).toBe("Close");
    const header = closeButton.parentElement;
    expect(header?.className).toContain("shrink-0");

    const bodyContent = screen.getByTestId("body-content");
    const body = bodyContent.parentElement;
    expect(body?.className).toContain("overflow-y-auto");

    const footerButton = screen.getByRole("button", { name: "Save" });
    const footer = footerButton.parentElement;
    expect(footer?.className).toContain("shrink-0");
    expect(footer?.className).toContain("border-t");

    rerender(
      <Dialog title="Layout" onClose={() => {}}>
        <div data-testid="body-content">Body</div>
      </Dialog>,
    );
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
    expect(dialog.querySelector(".border-t")).toBeNull();
  });

  it("uses max-w-md by default and max-w-lg when wide", () => {
    const { rerender } = renderDialog();
    const dialog = screen.getByRole("dialog");
    expect(dialog.className).toContain("max-w-md");
    expect(dialog.className).not.toContain("max-w-lg");

    rerender(
      <Dialog title="Wide" onClose={() => {}} wide>
        <p>Wide body</p>
      </Dialog>,
    );
    expect(dialog.className).toContain("max-w-lg");
    expect(dialog.className).not.toContain("max-w-md");
  });

  it("closes via the Close button, backdrop mouseDown, and Escape, but not panel mouseDown", () => {
    const onClose = vi.fn();
    render(<Dialog title="Closable" onClose={onClose}><p>Body</p></Dialog>);

    fireEvent.click(screen.getByRole("button", { name: "Close dialog" }));
    expect(onClose).toHaveBeenCalledTimes(1);

    const dialog = screen.getByRole("dialog");
    fireEvent.mouseDown(dialog);
    expect(onClose).toHaveBeenCalledTimes(1);

    fireEvent.mouseDown(dialog.parentElement!);
    expect(onClose).toHaveBeenCalledTimes(2);

    fireEvent.keyDown(document, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(3);
  });

  it("keeps input focus while typing with an inline onClose handler", () => {
    function TypingDialog() {
      const [text, setText] = useState("");
      return (
        <Dialog title="Typing" onClose={() => setText("")}>
          <input
            aria-label="Notes"
            value={text}
            onChange={(event) => setText(event.target.value)}
          />
        </Dialog>
      );
    }

    render(<TypingDialog />);
    const input = screen.getByLabelText("Notes") as HTMLInputElement;
    input.focus();
    expect(document.activeElement).toBe(input);

    fireEvent.change(input, { target: { value: "hello" } });
    expect(input.value).toBe("hello");
    expect(document.activeElement).toBe(input);

    fireEvent.change(input, { target: { value: "hello world" } });
    expect(input.value).toBe("hello world");
    expect(document.activeElement).toBe(input);
    expect(document.activeElement).not.toBe(screen.getByRole("button", { name: "Close dialog" }));
  });
});

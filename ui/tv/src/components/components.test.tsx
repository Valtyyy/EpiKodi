import { useState } from "react";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { axeViolations } from "../test/axe";
import {
  AnnouncerProvider,
  Button,
  Card,
  Dialog,
  FieldError,
  List,
  useAnnounce,
  type Politeness,
} from ".";

describe("Button", () => {
  it("is a native button that does not submit forms", () => {
    render(<Button>Lire</Button>);
    expect(screen.getByRole("button", { name: "Lire" })).toHaveAttribute("type", "button");
  });

  it("stays focusable when disabled but ignores activation", async () => {
    const onClick = vi.fn();
    const user = userEvent.setup();
    render(
      <Button disabled onClick={onClick}>
        Effacer
      </Button>,
    );
    const button = screen.getByRole("button", { name: "Effacer" });
    expect(button).toHaveAttribute("aria-disabled", "true");
    expect(button).not.toBeDisabled();
    await user.tab();
    expect(button).toHaveFocus();
    await user.keyboard("{Enter}");
    await user.click(button);
    expect(onClick).not.toHaveBeenCalled();
  });

  it("has no axe violations", async () => {
    const { container } = render(
      <>
        <Button>Lire</Button>
        <Button disabled>Effacer</Button>
      </>,
    );
    expect(await axeViolations(container)).toEqual([]);
  });
});

describe("Card", () => {
  it("is one button named by its visible text, image left out", () => {
    render(<Card title="Dune" subtitle="2021" imageSrc="artwork://1" />);
    const card = screen.getByRole("button", { name: "Dune 2021" });
    expect(within(card).getByRole("presentation")).toHaveAttribute("alt", "");
  });

  it("names the badge after the title and year, and can fill its cell", () => {
    render(<Card title="Dune" subtitle="2021" badge="À vérifier" fluid />);
    const card = screen.getByRole("button", { name: "Dune 2021 À vérifier" });
    expect(card).toHaveClass("w-full");
  });

  it("forwards activation", async () => {
    const onClick = vi.fn();
    render(<Card title="Dune" onClick={onClick} />);
    await userEvent.setup().click(screen.getByRole("button", { name: "Dune" }));
    expect(onClick).toHaveBeenCalledOnce();
  });

  it("has no axe violations, with or without an image", async () => {
    const { container } = render(
      <>
        <Card title="Dune" subtitle="2021" imageSrc="artwork://1" />
        <Card title="Arrival" />
      </>,
    );
    expect(await axeViolations(container)).toEqual([]);
  });
});

describe("List", () => {
  const films = [
    { id: 1, title: "Dune" },
    { id: 2, title: "Arrival" },
  ];
  const renderList = (items: typeof films) =>
    render(
      <List
        label="Films"
        items={items}
        getKey={(f) => f.id}
        renderItem={(f) => <Card title={f.title} />}
        empty="Aucun film"
      />,
    );

  it("keeps list semantics despite Tailwind's list-style reset", () => {
    renderList(films);
    const list = screen.getByRole("list", { name: "Films" });
    expect(list).toHaveAttribute("role", "list");
    expect(within(list).getAllByRole("listitem")).toHaveLength(2);
  });

  it("says it is empty instead of rendering an empty list", () => {
    renderList([]);
    expect(screen.queryByRole("list")).toBeNull();
    expect(screen.getByText("Aucun film")).toBeInTheDocument();
  });

  it("has no axe violations", async () => {
    const { container } = renderList(films);
    expect(await axeViolations(container)).toEqual([]);
  });
});

function Speaker({ message, politeness }: { message: string; politeness?: Politeness }) {
  const announce = useAnnounce();
  return <Button onClick={() => announce(message, politeness)}>Parler</Button>;
}

describe("AnnouncerProvider", () => {
  it("mounts its regions before any message", () => {
    render(<AnnouncerProvider>{null}</AnnouncerProvider>);
    expect(screen.getByRole("status", { name: "Annonces" }).textContent).toBe("");
    expect(screen.getByRole("alert", { name: "Annonces urgentes" }).textContent).toBe("");
  });

  it("routes by politeness", async () => {
    const user = userEvent.setup();
    render(
      <AnnouncerProvider>
        <Speaker message="Enregistré" />
      </AnnouncerProvider>,
    );
    await user.click(screen.getByRole("button", { name: "Parler" }));
    expect(screen.getByRole("status")).toHaveTextContent("Enregistré");
    expect(screen.getByRole("alert").textContent).toBe("");
  });

  it("sends assertive messages to the alert region", async () => {
    const user = userEvent.setup();
    render(
      <AnnouncerProvider>
        <Speaker message="Source injoignable" politeness="assertive" />
      </AnnouncerProvider>,
    );
    await user.click(screen.getByRole("button", { name: "Parler" }));
    expect(screen.getByRole("alert")).toHaveTextContent("Source injoignable");
    expect(screen.getByRole("status").textContent).toBe("");
  });

  it("replaces the node for a repeated message, so it is read again", async () => {
    const user = userEvent.setup();
    render(
      <AnnouncerProvider>
        <Speaker message="Enregistré" />
      </AnnouncerProvider>,
    );
    const button = screen.getByRole("button", { name: "Parler" });
    await user.click(button);
    const first = screen.getByRole("status").firstElementChild;
    await user.click(button);
    const second = screen.getByRole("status").firstElementChild;
    expect(second).toHaveTextContent("Enregistré");
    expect(second).not.toBe(first);
  });

  it("refuses to be used without a provider, rather than dropping messages", () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    expect(() => render(<Speaker message="x" />)).toThrow(
      "useAnnounce must be used inside <AnnouncerProvider>",
    );
  });
});

function DialogHarness({ onClose }: { onClose?: () => void }) {
  const [open, setOpen] = useState(false);
  return (
    <AnnouncerProvider>
      <Button onClick={() => setOpen(true)}>Supprimer</Button>
      {open && (
        <Dialog
          title="Supprimer le film ?"
          description="Le fichier reste sur la source."
          onClose={() => {
            onClose?.();
            setOpen(false);
          }}
        >
          <Speaker message="Film supprimé" />
          <Button onClick={() => setOpen(false)}>Annuler</Button>
        </Dialog>
      )}
    </AnnouncerProvider>
  );
}

async function openDialog() {
  const user = userEvent.setup();
  render(<DialogHarness />);
  const opener = screen.getByRole("button", { name: "Supprimer" });
  opener.focus();
  await user.keyboard("{Enter}");
  return { user, opener, dialog: screen.getByRole("dialog") };
}

describe("Dialog", () => {
  it("is a named, described modal", async () => {
    const { dialog } = await openDialog();
    expect(dialog).toHaveAttribute("aria-modal", "true");
    expect(dialog).toHaveAccessibleName("Supprimer le film ?");
    expect(dialog).toHaveAccessibleDescription("Le fichier reste sur la source.");
  });

  it("takes focus on open and gives it back to the opener on close", async () => {
    const { user, opener } = await openDialog();
    expect(screen.getByRole("button", { name: "Parler" })).toHaveFocus();
    await user.click(screen.getByRole("button", { name: "Annuler" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(opener).toHaveFocus();
  });

  it("closes on Escape, which the remote's back action replays", async () => {
    const onClose = vi.fn();
    const user = userEvent.setup();
    render(<DialogHarness onClose={onClose} />);
    await user.click(screen.getByRole("button", { name: "Supprimer" }));
    await user.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledOnce();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("button", { name: "Supprimer" })).toHaveFocus();
  });

  it("keeps Tab inside", async () => {
    const { user } = await openDialog();
    const speak = screen.getByRole("button", { name: "Parler" });
    const cancel = screen.getByRole("button", { name: "Annuler" });
    await user.tab();
    expect(cancel).toHaveFocus();
    await user.tab();
    expect(speak).toHaveFocus();
    await user.tab({ shift: true });
    expect(cancel).toHaveFocus();
  });

  it("announces inside itself, where aria-modal cannot hide the region", async () => {
    const { user, dialog } = await openDialog();
    await user.click(within(dialog).getByRole("button", { name: "Parler" }));
    expect(within(dialog).getByRole("status")).toHaveTextContent("Film supprimé");
  });

  it("has no axe violations while open", async () => {
    await openDialog();
    expect(await axeViolations(document.body)).toEqual([]);
  });
});

describe("FieldError", () => {
  const error = {
    code: "validation",
    message: "Texte trop long.",
    field: "room",
    suggestion: "40 caractères au maximum.",
  };

  it("describes its control with the message, then the fix", () => {
    render(
      <>
        <Button aria-invalid="true" aria-describedby="room-error">
          Pièce
        </Button>
        <FieldError id="room-error" error={error} />
      </>,
    );
    expect(screen.getByRole("button", { name: "Pièce" })).toHaveAccessibleDescription(
      "Texte trop long. 40 caractères au maximum.",
    );
  });

  it("shows no suggestion line when there is none", () => {
    const { container } = render(
      <FieldError id="e" error={{ code: "storage", message: "Disque plein." }} />,
    );
    expect(container.querySelectorAll("p")).toHaveLength(1);
  });

  it("has no axe violations", async () => {
    const { container } = render(<FieldError id="e" error={error} />);
    expect(await axeViolations(container)).toEqual([]);
  });
});

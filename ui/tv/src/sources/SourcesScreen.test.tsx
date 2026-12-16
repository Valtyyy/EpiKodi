import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import {
  TvApiProvider,
  createFakeApiClient,
  type SettingsSnapshot,
  type SourceStatus,
  type SourceView,
} from "@om/shared";
import { describe, expect, it, vi } from "vitest";
import App from "../App";
import { AnnouncerProvider } from "../components";
import { axeViolations } from "../test/axe";
import { SourcesScreen } from "./SourcesScreen";

const snapshot: SettingsSnapshot = {
  entries: [
    {
      source: "stored",
      value: { type: "bool", value: true },
      descriptor: {
        key: "interface.first_run_completed",
        section: "Configuration",
        label: "Assistant terminé",
        kind: { type: "bool" },
        default: { type: "bool", value: false },
        apply: "immediate",
        visible: false,
      },
    },
    {
      source: "default",
      value: { type: "bool", value: true },
      descriptor: {
        key: "interface.window_decorations",
        section: "Interface",
        label: "Barre de titre",
        kind: { type: "bool" },
        default: { type: "bool", value: true },
        apply: "immediate",
        visible: true,
      },
    },
  ],
  secrets: [],
  warnings: [],
};

const films: SourceView = {
  id: "films",
  name: "Films",
  source_type: "local",
  settings: { kind: "local", path: "/media/films" },
  location_label: "/media/films",
  has_password: false,
  health: null,
  last_scan_at_ms: null,
  editable: true,
};

const nas: SourceView = {
  id: "nas",
  name: "NAS",
  source_type: "smb",
  settings: {
    kind: "smb",
    host: "nas",
    port: "445",
    share: "Media",
    folder: "",
    domain: "",
    user: "bob",
  },
  location_label: "\\\\nas\\Media",
  has_password: true,
  health: null,
  last_scan_at_ms: null,
  editable: true,
};

const health: SourceStatus[] = [
  { source_id: "films", health: "online" },
  { source_id: "nas", health: "unreachable" },
];

function setup(views: SourceView[] = [films, nas]) {
  const client = createFakeApiClient(snapshot, health, views);
  const user = userEvent.setup();
  const utils = render(
    <TvApiProvider client={client}>
      <AnnouncerProvider>
        <SourcesScreen />
      </AnnouncerProvider>
    </TvApiProvider>,
  );
  return { client, user, ...utils };
}

// The screen's own regions come first; a dialog carries its own.
const announcements = () => screen.getAllByRole("status", { name: "Annonces" })[0];
const alerts = () => screen.getAllByRole("alert", { name: "Annonces urgentes" })[0];

/** Opens a text field of the form and types into the virtual keyboard. */
async function fill(user: UserEvent, form: HTMLElement, label: string, value: string) {
  await user.click(within(form).getByRole("button", { name: `${label} Vide` }));
  const keyboard = await screen.findByRole("dialog", { name: label });
  await user.keyboard(value);
  await user.click(within(keyboard).getByRole("button", { name: "Valider" }));
}

async function typePassword(user: UserEvent, form: HTMLElement, value: string) {
  await user.click(
    within(form).getByRole("button", { name: /(Saisir|Remplacer) le mot de passe/ }),
  );
  const keyboard = await screen.findByRole("dialog", { name: "Mot de passe" });
  await user.keyboard(value);
  await user.click(within(keyboard).getByRole("button", { name: "Valider" }));
}

async function openAddForm(user: UserEvent) {
  await user.click(await screen.findByRole("button", { name: "Ajouter une source" }));
  return screen.findByRole("dialog", { name: "Ajouter une source" });
}

async function fillShare(user: UserEvent, form: HTMLElement, userName = "") {
  await user.click(within(form).getByRole("button", { name: "Partage réseau" }));
  await fill(user, form, "Nom", "Salon");
  await fill(user, form, "Serveur", "nas2");
  await fill(user, form, "Partage", "Media");
  if (userName) await fill(user, form, "Utilisateur", userName);
}

describe("SourcesScreen", () => {
  it("lists every source with its type, location and live health", async () => {
    const { client } = setup();
    const list = await screen.findByRole("list", { name: "Sources" });
    const rows = within(list).getAllByRole("listitem");
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent("Dossier local : /media/films");
    expect(rows[0]).toHaveTextContent("État : En ligne");
    expect(rows[1]).toHaveTextContent("Partage réseau : \\\\nas\\Media");
    expect(rows[1]).toHaveTextContent("État : Injoignable");
    expect(screen.getByRole("button", { name: "Analyser NAS" })).toHaveAccessibleDescription(
      /Injoignable/,
    );

    client._emitUiEvent({ type: "source_health", source_id: "nas", health: "online" });
    await waitFor(() => expect(rows[1]).toHaveTextContent("État : En ligne"));
  });

  it("focuses the add button and says when there is no source", async () => {
    setup([]);
    expect(await screen.findByText(/Aucune source/)).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Ajouter une source" })).toHaveFocus(),
    );
  });

  it("binds a validation error to its field, then saves and scans the new folder", async () => {
    const { user, client } = setup([]);
    const form = await openAddForm(user);
    await fill(user, form, "Nom", "Concerts");
    await fill(user, form, "Chemin du dossier", "media");
    await user.click(within(form).getByRole("button", { name: "Enregistrer" }));

    const path = within(form).getByRole("button", { name: "Chemin du dossier media" });
    await waitFor(() => expect(path).toHaveAttribute("aria-invalid", "true"));
    expect(path).toHaveAccessibleDescription(/Chemin relatif\. Saisissez le chemin complet/);
    expect(within(form).getByRole("button", { name: /^Nom/ })).not.toHaveAttribute("aria-invalid");

    await user.click(path);
    const keyboard = await screen.findByRole("dialog", { name: "Chemin du dossier" });
    await user.keyboard("{Backspace>5/}/media/concerts");
    await user.click(within(keyboard).getByRole("button", { name: "Valider" }));
    expect(
      within(form).getByRole("button", { name: "Chemin du dossier /media/concerts" }),
    ).not.toHaveAttribute("aria-invalid");
    await user.click(within(form).getByRole("button", { name: "Enregistrer" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await screen.findByText("Dossier local : /media/concerts")).toBeInTheDocument();
    expect((await client.listSources()).map((s) => s.name)).toEqual(["Concerts"]);
    await waitFor(() =>
      expect(announcements()).toHaveTextContent(/Analyse de Concerts terminée : 0 ajouté/),
    );
  });

  it("shows a backend error under the field it names", async () => {
    const { user, client } = setup([]);
    vi.spyOn(client, "createSource").mockRejectedValueOnce({
      code: "validation",
      message: "Hôte invalide.",
      field: "host",
      suggestion: "Saisissez le nom ou l'adresse IP du serveur.",
    });
    const form = await openAddForm(user);
    await fillShare(user, form);
    await user.click(within(form).getByRole("button", { name: "Enregistrer" }));
    const host = within(form).getByRole("button", { name: "Serveur nas2" });
    await waitFor(() => expect(host).toHaveAttribute("aria-invalid", "true"));
    expect(host).toHaveAccessibleDescription(/Hôte invalide\. Saisissez le nom/);
  });

  it("reports an unanswered test as unverified and still saves", async () => {
    const { user, client } = setup([]);
    client._setConnectionTest({
      status: "unverified",
      message: "Source injoignable : \\\\nas2\\Media.",
      suggestion: "Vous pouvez enregistrer la source : son état sera suivi.",
    });
    const form = await openAddForm(user);
    await fillShare(user, form);
    const test = within(form).getByRole("button", { name: "Tester la connexion" });
    await user.click(test);
    await waitFor(() =>
      expect(test).toHaveAccessibleDescription(
        "Non vérifié : Source injoignable : \\\\nas2\\Media. Vous pouvez enregistrer la source : son état sera suivi.",
      ),
    );
    // Not an error: no field is marked invalid.
    expect(form.querySelector('[aria-invalid="true"]')).toBeNull();
    await user.click(within(form).getByRole("button", { name: "Enregistrer" }));
    expect(await screen.findByText("Partage réseau : \\\\nas2\\Media")).toBeInTheDocument();
  });

  it("puts refused credentials on the password, which is never rendered", async () => {
    const SECRET = "Tr0ub4dor&3";
    const { user, client } = setup([]);
    client._setConnectionTest({
      status: "credentials_refused",
      message: "Identifiants refusés par le serveur.",
      field: "password",
      suggestion: "Vérifiez l'utilisateur, le domaine et le mot de passe.",
    });
    const form = await openAddForm(user);
    await fillShare(user, form, "bob");
    await typePassword(user, form, SECRET);
    expect(within(form).getByText("Saisi, envoyé à l'enregistrement")).toBeInTheDocument();
    await user.click(within(form).getByRole("button", { name: "Tester la connexion" }));

    const password = within(form).getByRole("button", { name: "Remplacer le mot de passe" });
    await waitFor(() => expect(password).toHaveAttribute("aria-invalid", "true"));
    expect(password).toHaveAccessibleDescription(/Identifiants refusés par le serveur/);
    expect(document.body.innerHTML).not.toContain(SECRET);

    await user.click(within(form).getByRole("button", { name: "Enregistrer" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const [saved] = await client.listSources();
    expect(client._sourcePassword(saved.id)).toBe(SECRET);
    expect(saved.has_password).toBe(true);
    expect(document.body.innerHTML).not.toContain(SECRET);
  });

  it("asks for a password before saving a share with a user", async () => {
    const { user } = setup([]);
    const form = await openAddForm(user);
    await fillShare(user, form, "bob");
    await user.click(within(form).getByRole("button", { name: "Enregistrer" }));
    const password = within(form).getByRole("button", { name: "Saisir le mot de passe" });
    await waitFor(() => expect(password).toHaveAttribute("aria-invalid", "true"));
    expect(password).toHaveAccessibleDescription(/Mot de passe manquant/);
  });

  it("edits a share keeping its stored password, with the kind locked", async () => {
    const { user, client } = setup([nas]);
    await user.click(await screen.findByRole("button", { name: "Modifier NAS" }));
    const form = await screen.findByRole("dialog", { name: "Modifier NAS" });
    expect(within(form).getByRole("button", { name: "Dossier local" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    expect(within(form).getByRole("button", { name: "Serveur nas" })).toBeInTheDocument();
    expect(within(form).getByRole("button", { name: "Port Vide" })).toBeInTheDocument();
    expect(within(form).getByText("Enregistré")).toBeInTheDocument();

    const update = vi.spyOn(client, "updateSource");
    await user.click(within(form).getByRole("button", { name: "Enregistrer" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(update).toHaveBeenCalledWith("nas", expect.anything(), undefined);
  });

  it("rescans a source whose location changed, not one only renamed", async () => {
    const { user, client } = setup([films]);
    const rescan = vi.spyOn(client, "rescanSource");
    await user.click(await screen.findByRole("button", { name: "Modifier Films" }));
    let form = await screen.findByRole("dialog", { name: "Modifier Films" });
    await user.click(within(form).getByRole("button", { name: "Nom Films" }));
    let keyboard = await screen.findByRole("dialog", { name: "Nom" });
    await user.keyboard("{Backspace>5/}Cinéma");
    await user.click(within(keyboard).getByRole("button", { name: "Valider" }));
    await user.click(within(form).getByRole("button", { name: "Enregistrer" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(rescan).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "Modifier Cinéma" }));
    form = await screen.findByRole("dialog", { name: "Modifier Cinéma" });
    await user.click(within(form).getByRole("button", { name: "Chemin du dossier /media/films" }));
    keyboard = await screen.findByRole("dialog", { name: "Chemin du dossier" });
    await user.keyboard("{Backspace>5/}séries");
    await user.click(within(keyboard).getByRole("button", { name: "Valider" }));
    await user.click(within(form).getByRole("button", { name: "Enregistrer" }));
    await waitFor(() => expect(rescan).toHaveBeenCalledWith("films"));
  });

  it("deletes a source after confirmation", async () => {
    const { user, client } = setup();
    await user.click(await screen.findByRole("button", { name: "Supprimer NAS" }));
    const confirm = await screen.findByRole("dialog", { name: "Supprimer NAS ?" });
    expect(confirm).toHaveAccessibleDescription(/Rien n'est effacé du disque/);
    await user.click(within(confirm).getByRole("button", { name: "Supprimer" }));
    await waitFor(() => expect(screen.queryByText("NAS")).toBeNull());
    expect((await client.listSources()).map((s) => s.id)).toEqual(["films"]);
    expect(announcements()).toHaveTextContent("Source NAS supprimée");
  });

  it("shows a failed rescan on its row", async () => {
    const { user, client } = setup();
    vi.spyOn(client, "rescanSource").mockRejectedValueOnce({
      code: "unreachable",
      message: "source injoignable : nas",
    });
    const scan = await screen.findByRole("button", { name: "Analyser NAS" });
    await user.click(scan);
    await waitFor(() => expect(scan).toHaveAccessibleDescription(/source injoignable : nas/));
    expect(alerts()).toHaveTextContent("Analyse de NAS : source injoignable : nas");
  });

  it("has no axe violations, on the list and in the form", async () => {
    const { user, container } = setup();
    await screen.findByRole("list", { name: "Sources" });
    expect(await axeViolations(container)).toEqual([]);
    const form = await openAddForm(user);
    await user.click(within(form).getByRole("button", { name: "Partage réseau" }));
    expect(await axeViolations(container)).toEqual([]);
  });
});

describe("home tabs", () => {
  it("opens on Accueil and walks to Films, Séries, Musique, Sources then Réglages with the arrows", async () => {
    const user = userEvent.setup();
    render(<App client={createFakeApiClient(snapshot, health, [films])} />);
    expect(await screen.findByRole("heading", { name: "Accueil", level: 1 })).toBeInTheDocument();
    const homeTab = screen.getByRole("tab", { name: "Accueil" });
    expect(homeTab).toHaveAttribute("aria-selected", "true");

    homeTab.focus();
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("tab", { name: "Films" })).toHaveFocus();
    expect(await screen.findByRole("heading", { name: "Films", level: 1 })).toBeInTheDocument();
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("tab", { name: "Séries" })).toHaveFocus();
    expect(await screen.findByRole("heading", { name: "Séries", level: 1 })).toBeInTheDocument();
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("tab", { name: "Musique" })).toHaveFocus();
    expect(await screen.findByRole("heading", { name: "Musique", level: 1 })).toBeInTheDocument();
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("tab", { name: "Sources" })).toHaveFocus();
    expect(await screen.findByRole("heading", { name: "Sources", level: 1 })).toBeInTheDocument();
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("tab", { name: "Réglages" })).toHaveFocus();
    expect(await screen.findByRole("heading", { name: "Réglages" })).toBeInTheDocument();

    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("switch", { name: "Barre de titre" })).toHaveFocus();
    await user.keyboard("{ArrowUp}");
    expect(screen.getByRole("tab", { name: "Réglages" })).toHaveFocus();
  });
});

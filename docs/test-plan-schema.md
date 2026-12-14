# Test Plan & Replay Schema (`YAML`)

RecettePilot uses declarative YAML test plans so scenarios can be written by humans, generated from specs, executed by AI, and replayed deterministically.

---

## 1. Example Test Plan

```yaml
suite:
  name: "Bluestocks E2E Recette"
  base_url: "https://dev.bluestocks.xyz"
  language: "fr"

variables:
  RUN_PREFIX: "RECETTE-"
  MAGASIN_NAME: "Magasin principal (M1)"
  SUPPLIER_NAME: "{{RUN_PREFIX}}FRN-01"
  CUSTOMER_NAME: "{{RUN_PREFIX}}CLI-01"
  PRODUCT_NAME: "{{RUN_PREFIX}}ART-01"
  QTY_APPRO: 10
  UNIT_PRICE_BUY: 10000
  UNIT_PRICE_SELL: 15000

accounts:
  gerant:
    role: "Gérant"
    email: "gerant@magasin.mg"
    login_mode: "test_account_button"
  magasinier:
    role: "Magasinier"
    email: "magasinier@magasin.mg"
    login_mode: "test_account_button"

scenarios:
  - id: "T08"
    module: "Approvisionnement / Achat"
    title: "Création Avant-saisie d'Achat"
    account: "gerant"
    routes:
      - "/purchases/avant-saisie/create"
      - "/purchases/avant-saisie/[id]"
      - "/purchases/avant-saisie/[id]/edit"
    steps:
      - "Ouvrir /purchases/avant-saisie/create"
      - "Sélectionner {{SUPPLIER_NAME}}, N° facture {{RUN_PREFIX}}T08, entrepôt Dépôt Boutique"
      - "Créer la facture et enregistrer son ID et numéro interne dans le registre"
      - "Éditer la fiche et vérifier la persistance après rechargement"
    cross_checks:
      - "L'achat apparaît dans /purchases/saisie"
      - "Aucune erreur HTTP 500"
    capture_screenshot: true
```

---

## 2. Recorded Replay Trace Format

During execution, every UI action is recorded in SQLite (and optionally exported to Markdown/JSON) so a scenario can be replayed with new variables (e.g., `RUN_PREFIX: "RECETTE-R2-"`):

```json
{
  "scenario_id": "T08",
  "status": "partial",
  "duration_ms": 14200,
  "entities_created": [
    {
      "type": "supplier_invoice",
      "id": 107,
      "code": "FI-M1-122026-00001",
      "reference": "RECETTE-T08"
    }
  ],
  "http_errors": [],
  "steps": [
    {
      "index": 1,
      "action": "navigate",
      "target": "/purchases/avant-saisie/create",
      "value": null,
      "observed": "HTTP 200; form loaded"
    },
    {
      "index": 2,
      "action": "fill",
      "target": "N° facture fournisseur",
      "value": "{{RUN_PREFIX}}T08",
      "observed": "Input updated"
    },
    {
      "index": 3,
      "action": "click",
      "target": "Créer",
      "value": null,
      "observed": "POST /supplier-invoices -> 201 Created (id: 107)"
    }
  ]
}
```

---

## 3. Classification Rules

Every finding discovered during a run must be tagged with one of five categories:

1. **`blocking`** (`Bloquant`) — Core business workflow cannot be completed (no workaround).
2. **`critical`** (`Critique`) — Financial miscalculation, stock/ledger corruption, data loss, or workflow deadlock.
3. **`medium`** (`Moyen`) — Functional bug with workaround, unexpected `404`/`403` background call, or missing validation.
4. **`ui_ux`** (`UI / Ergonomie`) — Formatting glitch, stale form state, duplicate button, or misleading label.
5. **`change_request`** (`Évolution / Question Métier`) — Feature addition, label change, or business-rule clarification (tracked separately from bugs).

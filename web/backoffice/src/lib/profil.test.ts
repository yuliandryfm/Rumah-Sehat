// trace: TD-89(a) (menu backoffice menurut sub-peran dari GET /backoffice/v1/me), KEPUTUSAN-621 (gagal-tertutup), KEPUTUSAN-622
import { describe, expect, test } from "vitest";
import { ITEM_NAV, SUB_PERAN, menuUntuk } from "./navigasi.ts";
import { LABEL_SUB_PERAN, profilDariRespons } from "./profil.ts";
import { PATH_PROFIL, ambilProfilAdmin, type DepsProfil } from "./server/profil.ts";

const KODE = Object.keys(LABEL_SUB_PERAN) as (keyof typeof LABEL_SUB_PERAN)[];
const API = new URL("http://api.internal:8080/");
const CID = "0193a5e6-7f00-7abc-8def-0123456789ab";

function amplop(email: string, subRoles: readonly string[]): unknown {
  return {
    response_code: "2000000",
    response_description: "Berhasil",
    data: { email, sub_roles: subRoles },
    correlation_id: CID,
  };
}

interface Panggilan {
  readonly url: string;
  readonly init: RequestInit | undefined;
}

/** `fetch` palsu yang mencatat panggilan dan menjawab dengan `jawab`. */
function fetchPalsu(jawab: (init: RequestInit | undefined) => Promise<Response>): { fetch: typeof fetch; panggilan: Panggilan[] } {
  const panggilan: Panggilan[] = [];
  const f = (u: URL | RequestInfo, init?: RequestInit): Promise<Response> => {
    panggilan.push({ url: u instanceof URL ? u.href : typeof u === "string" ? u : u.url, init });
    return jawab(init);
  };
  return { fetch: f, panggilan };
}

const tokenUji = (): Promise<string | null> => Promise.resolve("token-akses-uji");

function deps(over: Partial<DepsProfil> & Pick<DepsProfil, "fetch">): DepsProfil {
  return { token: tokenUji, apiBase: API, correlationId: CID, ...over };
}

const beranda = ITEM_NAV.filter((i) => i.untuk === "semua").map((i) => i.href);

describe("profil admin dari GET /backoffice/v1/me", () => {
  test("ketujuh kode sub-peran API dipetakan ke ketujuh label navigasi (PRD §3.1)", () => {
    expect(KODE).toEqual(["super_admin", "verifier", "customer_service", "finance", "content", "auditor", "privacy_officer"]);
    expect(new Set(Object.values(LABEL_SUB_PERAN))).toEqual(new Set(SUB_PERAN));
  });

  test("setiap sub-peran hanya melihat menunya sendiri ditambah menu untuk semua", () => {
    for (const kode of KODE) {
      const profil = profilDariRespons(200, amplop("admin@contoh.id", [kode]));
      const label = LABEL_SUB_PERAN[kode];
      expect(profil).toEqual({ email: "admin@contoh.id", subPeran: [label] });
      const menu = menuUntuk(profil?.subPeran ?? []);
      for (const item of menu) {
        expect(item.untuk === "semua" || item.untuk.some((s) => s === label)).toBe(true);
      }
      expect(menu.map((i) => i.href)).toEqual(expect.arrayContaining(beranda));
    }
    const menu = (kode: string) => menuUntuk(profilDariRespons(200, amplop("a@contoh.id", [kode]))?.subPeran ?? []).map((i) => i.href);
    expect(menu("content")).toContain("/konten");
    expect(menu("verifier")).toEqual(expect.arrayContaining(["/verifikasi", "/verifikasi-perusahaan"]));
    expect(menu("auditor")).toContain("/audit-log");
    expect(menu("super_admin")).toContain("/audit-log");
    expect(menu("content")).not.toContain("/audit-log");
    expect(menu("finance")).not.toContain("/konten");
    expect(menu("auditor")).not.toContain("/verifikasi");
  });

  test("beberapa sub-peran: gabungan menu; kode tidak dikenal dan duplikat diabaikan", () => {
    const profil = profilDariRespons(200, amplop("a@contoh.id", ["content", "peran_karangan", "content", "verifier"]));
    expect(profil?.subPeran).toEqual(["Konten", "Verifikator"]);
    expect(profilDariRespons(200, amplop("a@contoh.id", ["__proto__", "toString"]))?.subPeran).toEqual([]);
  });

  test("badan tidak sesuai kontrak → null (hanya menu untuk semua)", () => {
    for (const badan of [
      null,
      "teks",
      {},
      { data: null },
      { data: { sub_roles: ["content"] } },
      { data: { email: "", sub_roles: ["content"] } },
      { data: { email: "a@contoh.id", sub_roles: "content" } },
      { data: { email: "a@contoh.id", sub_roles: [1] } },
      { data: { email: "a".repeat(321), sub_roles: ["content"] } },
    ]) {
      expect(profilDariRespons(200, badan)).toBeNull();
    }
    expect(profilDariRespons(403, amplop("a@contoh.id", ["content"]))).toBeNull();
    expect(menuUntuk([]).map((i) => i.href)).toEqual(beranda);
  });
});

describe("ambilProfilAdmin (server BFF)", () => {
  test("memanggil API Rust dengan token sesi, ID korelasi, tanpa cache; profil terisi", async () => {
    const f = fetchPalsu(() => Promise.resolve(Response.json(amplop("admin@contoh.id", ["auditor"]))));
    const profil = await ambilProfilAdmin(deps({ fetch: f.fetch }));
    expect(profil).toEqual({ email: "admin@contoh.id", subPeran: ["Auditor"] });
    expect(f.panggilan).toHaveLength(1);
    const p = f.panggilan[0];
    expect(p?.url).toBe(`http://api.internal:8080/${PATH_PROFIL}`);
    const h = new Headers(p?.init?.headers);
    expect(h.get("authorization")).toBe("Bearer token-akses-uji");
    expect(h.get("x-correlation-id")).toBe(CID);
    expect(p?.init?.method).toBe("GET");
    expect(p?.init?.cache).toBe("no-store");
    expect(p?.init?.redirect).toBe("manual");
  });

  test("basis API dengan path tetap disambung tanpa garis miring ganda", async () => {
    const f = fetchPalsu(() => Promise.resolve(Response.json(amplop("a@contoh.id", ["content"]))));
    await ambilProfilAdmin(deps({ apiBase: new URL("http://api.internal/api/"), fetch: f.fetch }));
    expect(f.panggilan[0]?.url).toBe("http://api.internal/api/backoffice/v1/me");
  });

  test("endpoint galat (401, 403, 404, 500, 503) → null", async () => {
    for (const status of [401, 403, 404, 500, 503]) {
      const f = fetchPalsu(() => Promise.resolve(Response.json({ response_code: `${String(status)}0001` }, { status })));
      expect(await ambilProfilAdmin(deps({ fetch: f.fetch }))).toBeNull();
    }
  });

  test("galat jaringan, JSON rusak, token tidak ada, atau token gagal → null", async () => {
    const putus = fetchPalsu(() => Promise.reject(new TypeError("fetch failed")));
    expect(await ambilProfilAdmin(deps({ fetch: putus.fetch }))).toBeNull();
    const rusak = fetchPalsu(() =>
      Promise.resolve(new Response("{bukan json", { status: 200, headers: { "content-type": "application/json" } })),
    );
    expect(await ambilProfilAdmin(deps({ fetch: rusak.fetch }))).toBeNull();
    const tanpaToken = fetchPalsu(() => Promise.resolve(Response.json(amplop("a@contoh.id", ["content"]))));
    expect(await ambilProfilAdmin(deps({ token: () => Promise.resolve(null), fetch: tanpaToken.fetch }))).toBeNull();
    expect(tanpaToken.panggilan).toHaveLength(0);
    const tokenGagal = fetchPalsu(() => Promise.resolve(Response.json(amplop("a@contoh.id", ["content"]))));
    expect(
      await ambilProfilAdmin(deps({ token: () => Promise.reject(new Error("valkey tidak tersedia")), fetch: tokenGagal.fetch })),
    ).toBeNull();
    expect(tokenGagal.panggilan).toHaveLength(0);
  });

  test("batas waktu habis → null", async () => {
    const lambat = fetchPalsu(
      (init) =>
        new Promise<Response>((_, tolak) => {
          init?.signal?.addEventListener("abort", () => {
            tolak(new Error("dibatalkan"));
          });
        }),
    );
    expect(await ambilProfilAdmin(deps({ fetch: lambat.fetch, timeoutMs: 20 }))).toBeNull();
  });
});

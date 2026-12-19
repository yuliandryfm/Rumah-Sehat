// trace: TD-89(a) (menu backoffice menurut sub-peran dari GET /backoffice/v1/me), KEPUTUSAN-621 (gagal-tertutup), KEPUTUSAN-622
import { RC } from "@rs/api-client";
import { amplop as buatAmplop, amplopGalat } from "@rs/api-client/testing";
import { describe, expect, test } from "vitest";
import { ITEM_NAV, SUB_PERAN, menuUntuk } from "./navigasi.ts";
import { LABEL_SUB_PERAN, profilDariRespons } from "./profil.ts";
import {
  PATH_PROFIL,
  PATH_SESI_BERAKHIR,
  ambilProfilAdmin,
  terapkanProfil,
  type AksiSesi,
  type DepsProfil,
  type HasilProfil,
} from "./server/profil.ts";

const KODE = Object.keys(LABEL_SUB_PERAN) as (keyof typeof LABEL_SUB_PERAN)[];
const API = new URL("http://api.internal:8080/");
const CID = "0193a5e6-7f00-7abc-8def-0123456789ab";

function amplop(email: string, subRoles: readonly string[], apps?: unknown): unknown {
  return buatAmplop({ email, sub_roles: subRoles, ...(apps === undefined ? {} : { apps }) });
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
      expect(profil).toEqual({ email: "admin@contoh.id", subPeran: [label], aplikasi: [] });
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

  test("CR-063: aplikasi Back Office urut tampilan; kode tidak dikenal dan duplikat diabaikan; isian rusak = tanpa aplikasi", () => {
    const profil = profilDariRespons(200, amplop("a@contoh.id", ["verifier"], ["general", "aplikasi_karangan", "patient_app", "general"]));
    expect(profil?.aplikasi).toEqual(["patient_app", "general"]);
    expect(profilDariRespons(200, amplop("a@contoh.id", ["verifier"], ["__proto__", "toString"]))?.aplikasi).toEqual([]);
    for (const rusak of ["general", [1], null, { general: true }]) {
      expect(profilDariRespons(200, amplop("a@contoh.id", ["verifier"], rusak))?.aplikasi).toEqual([]);
    }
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

const GAGAL: HasilProfil = { jenis: "gagal" };
const DITOLAK_401: HasilProfil = { jenis: "ditolak", alasan: "upstream_401" };

describe("ambilProfilAdmin (server BFF)", () => {
  test("memanggil API Rust dengan token sesi, ID korelasi, tanpa cache; profil terisi", async () => {
    const f = fetchPalsu(() => Promise.resolve(Response.json(amplop("admin@contoh.id", ["auditor"]))));
    const hasil = await ambilProfilAdmin(deps({ fetch: f.fetch }));
    expect(hasil).toEqual({ jenis: "ada", profil: { email: "admin@contoh.id", subPeran: ["Auditor"], aplikasi: [] } });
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

  test("401 dibedakan dari galat lain: ditolak (upstream_401); 403, 404, 500, 503 → gagal", async () => {
    const f401 = fetchPalsu(() => Promise.resolve(Response.json(amplopGalat(RC.belumLogin), { status: 401 })));
    expect(await ambilProfilAdmin(deps({ fetch: f401.fetch }))).toEqual(DITOLAK_401);
    for (const [status, rc] of [
      [403, RC.tidakDiizinkan],
      [404, RC.tidakDitemukan],
      [500, "9001"],
      [503, "9003"],
    ] as const) {
      const f = fetchPalsu(() => Promise.resolve(Response.json(amplopGalat(rc), { status })));
      expect(await ambilProfilAdmin(deps({ fetch: f.fetch }))).toEqual(GAGAL);
    }
  });

  test("token sesi tidak dapat disegarkan (dicabut) → ditolak tanpa memanggil API", async () => {
    const f = fetchPalsu(() => Promise.resolve(Response.json(amplop("a@contoh.id", ["content"]))));
    expect(await ambilProfilAdmin(deps({ token: () => Promise.resolve(null), fetch: f.fetch }))).toEqual({
      jenis: "ditolak",
      alasan: "refresh_rejected",
    });
    expect(f.panggilan).toHaveLength(0);
  });

  test("galat jaringan, JSON rusak, badan salah bentuk, atau token tidak tersedia → gagal", async () => {
    const putus = fetchPalsu(() => Promise.reject(new TypeError("fetch failed")));
    expect(await ambilProfilAdmin(deps({ fetch: putus.fetch }))).toEqual(GAGAL);
    const rusak = fetchPalsu(() =>
      Promise.resolve(new Response("{bukan json", { status: 200, headers: { "content-type": "application/json" } })),
    );
    expect(await ambilProfilAdmin(deps({ fetch: rusak.fetch }))).toEqual(GAGAL);
    const salah = fetchPalsu(() => Promise.resolve(Response.json({ data: { email: "" } })));
    expect(await ambilProfilAdmin(deps({ fetch: salah.fetch }))).toEqual(GAGAL);
    const tokenGagal = fetchPalsu(() => Promise.resolve(Response.json(amplop("a@contoh.id", ["content"]))));
    expect(
      await ambilProfilAdmin(deps({ token: () => Promise.reject(new Error("valkey tidak tersedia")), fetch: tokenGagal.fetch })),
    ).toEqual(GAGAL);
    expect(tokenGagal.panggilan).toHaveLength(0);
  });

  test("tenggat tunggal mencakup panggilan API: API menggantung → gagal dan panggilan dibatalkan", async () => {
    let dibatalkan = false;
    const lambat = fetchPalsu(
      (init) =>
        new Promise<Response>((_, tolak) => {
          init?.signal?.addEventListener("abort", () => {
            dibatalkan = true;
            tolak(new Error("dibatalkan"));
          });
        }),
    );
    expect(await ambilProfilAdmin(deps({ fetch: lambat.fetch, timeoutMs: 20 }))).toEqual(GAGAL);
    expect(dibatalkan).toBe(true);
  });

  test("tenggat tunggal mencakup penyegaran token: token menggantung → gagal tanpa memanggil API", async () => {
    const f = fetchPalsu(() => Promise.resolve(Response.json(amplop("a@contoh.id", ["content"]))));
    const mulai = Date.now();
    const hasil = await ambilProfilAdmin(
      deps({ token: () => new Promise<string | null>(() => undefined), fetch: f.fetch, timeoutMs: 30 }),
    );
    expect(hasil).toEqual(GAGAL);
    expect(Date.now() - mulai).toBeLessThan(2_000);
    expect(f.panggilan).toHaveLength(0);
  });
});

class Dialihkan extends Error {
  constructor(readonly path: string) {
    super(`dialihkan ke ${path}`);
  }
}

interface Catatan {
  readonly dihancurkan: string[];
  readonly keamanan: { event: string; fields: Readonly<Record<string, string>> }[];
  readonly galat: string[];
}

function aksiUji(hancurkanGagal = false): { aksi: AksiSesi; catatan: Catatan } {
  const catatan: Catatan = { dihancurkan: [], keamanan: [], galat: [] };
  const aksi: AksiSesi = {
    hancurkan: (id) => {
      if (hancurkanGagal) return Promise.reject(new Error("valkey tidak tersedia"));
      catatan.dihancurkan.push(id);
      return Promise.resolve();
    },
    logger: {
      security: (event, fields) => {
        catatan.keamanan.push({ event, fields });
      },
      error: (event) => {
        catatan.galat.push(event);
      },
    },
    alihkan: (path) => {
      throw new Dialihkan(path);
    },
    correlationId: CID,
  };
  return { aksi, catatan };
}

describe("terapkanProfil: 401 mengakhiri sesi BFF (review keamanan N-1)", () => {
  test("ada → profil; gagal → null (menu semua); sesi tidak disentuh", async () => {
    const { aksi, catatan } = aksiUji();
    const profil = { email: "a@contoh.id", subPeran: ["Konten"] as const, aplikasi: ["public_site"] as const };
    expect(await terapkanProfil({ jenis: "ada", profil }, "sid-uji", aksi)).toBe(profil);
    expect(await terapkanProfil(GAGAL, "sid-uji", aksi)).toBeNull();
    expect(catatan.dihancurkan).toHaveLength(0);
    expect(catatan.keamanan).toHaveLength(0);
  });

  test("401 → sesi BFF dihapus, bff_session_revoked upstream_401 dicatat tanpa ID sesi, dialihkan ke halaman sesi berakhir", async () => {
    const { aksi, catatan } = aksiUji();
    await expect(terapkanProfil(DITOLAK_401, "sid-uji", aksi)).rejects.toEqual(new Dialihkan(PATH_SESI_BERAKHIR));
    expect(catatan.dihancurkan).toEqual(["sid-uji"]);
    expect(catatan.keamanan).toEqual([{ event: "bff_session_revoked", fields: { reason: "upstream_401", correlation_id: CID } }]);
    expect(JSON.stringify(catatan.keamanan)).not.toContain("sid-uji");
    // Tujuan di luar grup terautentikasi dan bukan rute login (tanpa putaran pengalihan).
    expect(PATH_SESI_BERAKHIR).toBe("/sesi-berakhir");
    expect(PATH_SESI_BERAKHIR.startsWith("/auth")).toBe(false);
  });

  test("token dicabut → sesi dihapus dengan alasan refresh_rejected", async () => {
    const { aksi, catatan } = aksiUji();
    await expect(terapkanProfil({ jenis: "ditolak", alasan: "refresh_rejected" }, "sid-uji", aksi)).rejects.toBeInstanceOf(Dialihkan);
    expect(catatan.keamanan[0]?.fields["reason"]).toBe("refresh_rejected");
  });

  test("penghapusan sesi gagal → dicatat, pengguna tetap dialihkan", async () => {
    const { aksi, catatan } = aksiUji(true);
    await expect(terapkanProfil(DITOLAK_401, "sid-uji", aksi)).rejects.toEqual(new Dialihkan(PATH_SESI_BERAKHIR));
    expect(catatan.galat).toEqual(["bff_session_destroy_failed"]);
    expect(catatan.keamanan[0]?.event).toBe("bff_session_revoked");
  });
});

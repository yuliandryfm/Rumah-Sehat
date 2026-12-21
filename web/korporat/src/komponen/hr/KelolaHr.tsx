"use client";

import { Alert, Button, Checkbox, DataTable, Dialog, Icon, PageHeader, Skeleton, StatusBadge, TextField, TwoLineCell } from "@rs/ui";
import { useCallback, useEffect, useMemo, useRef, useState, type SyntheticEvent } from "react";
import {
  KODE_CSRF_DITOLAK,
  KODE_SUDAH_NONAKTIF,
  KODE_SUPER_ADMIN_TERAKHIR,
  buatKlienHr,
  type AnggotaHr,
  type Gagal,
  type KlienHr,
} from "../../lib/hr/klien.ts";
import {
  EMAIL_MAKS,
  LABEL_PERAN,
  LABEL_STATUS,
  PESAN_UNDANGAN_DIPROSES,
  aksiPeran,
  jumlahSuperAdminAktif,
  dapatDinonaktifkan,
  emailTampakValid,
  namaTampil,
  sayaSuperAdmin,
  type AksiPeran,
} from "../../lib/hr/model.ts";
import type { KlienPemulihan } from "../../lib/pemulihan/klien.ts";
import { TautanPemulihan } from "../pemulihan/TautanPemulihan.tsx";
import { GalatAkses, adalahGalatAkses } from "./GalatAkses.tsx";
import { KepalaHero } from "../KepalaHero.tsx";

export interface KelolaHrProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienHr;
  readonly klienPemulihan?: KlienPemulihan;
  readonly arahkan?: (url: string) => void;
}

/** Aksi yang menunggu konfirmasi di dialog. */
type Jenis = "nonaktif" | AksiPeran;
interface Konfirmasi {
  readonly jenis: Jenis;
  readonly a: AnggotaHr;
}

/**
 * 403 saat AKSI (bukan saat memuat): daftar sudah termuat, jadi perusahaan Aktif; yang tersisa adalah pemanggil bukan
 * (lagi) Super Admin HR, mis. perannya baru dicabut Super Admin lain. Ditampilkan sebagai pesan biasa dan daftar dimuat
 * ulang, bukan layar "perusahaan belum aktif" (CR-054 P2).
 */
const PESAN_BUKAN_SUPER_ADMIN =
  "Hanya Super Admin HR yang dapat melakukan ini. Peran Anda mungkin baru diubah; daftar dimuat ulang sesuai peran Anda saat ini.";

function galatAksi(h: Gagal): Gagal {
  return h.status === 403 && h.kode !== KODE_CSRF_DITOLAK ? { ...h, pesan: PESAN_BUKAN_SUPER_ADMIN } : h;
}

/** Hanya 401 dari aksi yang dipetakan ke layar sesi/akun; 403 aksi ditangani `galatAksi`. */
const sesiBerakhir = (g: Gagal | null): boolean => g !== null && g.status === 401 && adalahGalatAkses(g);

const JUDUL_GAGAL: Record<Jenis, string> = {
  nonaktif: "Tidak dapat dinonaktifkan",
  naikkan: "Peran tidak dapat diubah",
  turunkan: "Peran tidak dapat diubah",
  mundur: "Tidak dapat mundur dari Super Admin HR",
};

/**
 * Tim HR (wireframe K01 layar 10, US-1904 AC2/AC3/AC5; CR-054 paket 2): daftar anggota HR perusahaan beserta perannya.
 * Super Admin HR (KEPUTUSAN-1587) mengundang (dengan opsi "jadikan Super Admin"), menonaktifkan, menaikkan dan
 * menurunkan peran HR lain, serta mundur dari Super Admin bila masih ada Super Admin aktif lain. HR biasa hanya melihat
 * daftar. Peran pemanggil dibaca dari barisnya sendiri di daftar; server tetap penentu (403 untuk HR biasa, 409 `3134`
 * untuk Super Admin terakhir, 409 `3105` untuk HR aktif terakhir) dan penolakannya ditampilkan apa adanya.
 * Konfirmasi memakai Dialog (`alertdialog`, audit desain korporat #13): fokus pindah ke dialog dan kembali ke tombol
 * pemicu saat dibatalkan; Escape membatalkan kecuali saat permintaan berjalan. Jawaban 202 undangan seragam untuk email
 * baru dan email terpakai, dan UI menampilkan satu pesan tetap tanpa menyebut email (anti-enumerasi, KEPUTUSAN-306).
 */
export function KelolaHr({ csrfToken, klien, klienPemulihan, arahkan }: KelolaHrProps) {
  const api = useMemo(() => klien ?? buatKlienHr(csrfToken), [klien, csrfToken]);
  const [anggota, setAnggota] = useState<readonly AnggotaHr[] | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [gagalAksi, setGagalAksi] = useState<{ readonly g: Gagal; readonly jenis: Jenis } | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [konfirmasi, setKonfirmasi] = useState<Konfirmasi | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [formUndang, setFormUndang] = useState(false);
  const [emailUndang, setEmailUndang] = useState("");
  const [undangSuperAdmin, setUndangSuperAdmin] = useState(false);
  const [galatEmail, setGalatEmail] = useState<string | null>(null);
  const [galatUndang, setGalatUndang] = useState<Gagal | null>(null);
  const [undangSibuk, setUndangSibuk] = useState(false);
  const [infoUndang, setInfoUndang] = useState(false);
  const pemicu = useRef<HTMLElement | null>(null);

  const muat = useCallback(async () => {
    const h = await api.daftar();
    if (h.ok) {
      setAnggota(h.data);
      setGalat(null);
    } else {
      setGalat(h);
    }
  }, [api]);

  useEffect(() => {
    void muat();
  }, [muat]);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;
  // 401 saat aksi (sesi dicabut atau akun nonaktif di tengah jalan) sama dengan saat memuat.
  if (sesiBerakhir(galatUndang)) return <GalatAkses galat={galatUndang} {...(arahkan === undefined ? {} : { arahkan })} />;
  if (sesiBerakhir(gagalAksi?.g ?? null))
    return <GalatAkses galat={gagalAksi?.g ?? null} {...(arahkan === undefined ? {} : { arahkan })} />;

  const superAdmin = anggota !== null && sayaSuperAdmin(anggota);

  const bukaUndang = () => {
    setInfoUndang(false);
    setGalatUndang(null);
    setGalatEmail(null);
    setFormUndang(true);
  };
  const tutupUndang = () => {
    setFormUndang(false);
    setEmailUndang("");
    setUndangSuperAdmin(false);
    setGalatEmail(null);
    setGalatUndang(null);
  };
  const kirimUndang = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (undangSibuk) return;
    setGalatUndang(null);
    setInfoUndang(false);
    if (!emailTampakValid(emailUndang)) {
      setGalatEmail("Masukkan email yang valid, misalnya nama@perusahaan.example.");
      return;
    }
    setGalatEmail(null);
    setUndangSibuk(true);
    const h = undangSuperAdmin ? await api.undang(emailUndang.trim(), true) : await api.undang(emailUndang.trim());
    setUndangSibuk(false);
    if (!h.ok) {
      if (h.status === 422) setGalatEmail(h.pesan);
      else {
        setGalatUndang(galatAksi(h));
        if (h.status === 403 && h.kode !== KODE_CSRF_DITOLAK) await muat();
      }
      return;
    }
    // Pesan tetap, tidak bergantung isi respons: sama untuk email baru dan email yang sudah terdaftar.
    setFormUndang(false);
    setEmailUndang("");
    setUndangSuperAdmin(false);
    setInfoUndang(true);
    setInfo(null);
    await muat();
  };
  const mulai = (jenis: Jenis, a: AnggotaHr, el: HTMLElement) => {
    pemicu.current = el;
    setInfo(null);
    setInfoUndang(false);
    setGagalAksi(null);
    setKonfirmasi({ jenis, a });
  };
  const batal = () => {
    setKonfirmasi(null);
    pemicu.current?.focus();
  };
  const jalankan = async () => {
    if (konfirmasi === null) return;
    const { jenis, a } = konfirmasi;
    setSibuk(true);
    if (jenis === "nonaktif") {
      const h = await api.nonaktifkan(a.corporate_member_id);
      setSibuk(false);
      setKonfirmasi(null);
      if (!h.ok) {
        setGagalAksi({ g: galatAksi(h), jenis });
        // Daftar basi (mis. HR sudah dinonaktifkan pihak lain atau peran berubah): muat ulang sesuai server.
        if (h.kode === KODE_SUDAH_NONAKTIF || h.status === 404 || (h.status === 403 && h.kode !== KODE_CSRF_DITOLAK)) await muat();
        return;
      }
      setInfo(
        h.data.identity_provider_synced
          ? `${namaTampil(a)} dinonaktifkan dan tidak dapat masuk lagi.`
          : `${namaTampil(a)} dinonaktifkan. Akses sudah ditutup; sesi masuknya diakhiri menyusul.`,
      );
      await muat();
      return;
    }
    const h = await api.ubahPeran(a.corporate_member_id, jenis === "naikkan" ? "super_admin" : "hr");
    setSibuk(false);
    setKonfirmasi(null);
    if (!h.ok) {
      setGagalAksi({ g: galatAksi(h), jenis });
      if (h.kode !== KODE_SUPER_ADMIN_TERAKHIR && h.kode !== KODE_CSRF_DITOLAK) await muat();
      return;
    }
    setInfo(
      jenis === "naikkan"
        ? `${namaTampil(a)} kini Super Admin HR.`
        : jenis === "turunkan"
          ? `Peran Super Admin ${namaTampil(a)} dicabut. ${namaTampil(a)} tetap dapat memakai menu kerja.`
          : "Anda tidak lagi Super Admin HR. Anda tetap dapat memakai menu kerja.",
    );
    await muat();
  };

  return (
    <section aria-labelledby="judul-tim-hr" className="kp-halaman">
      <KepalaHero ilustrasi="peserta">
        <PageHeader
          title="Tim HR"
          titleId="judul-tim-hr"
          description={
            superAdmin
              ? "Anda Super Admin HR: undang, nonaktifkan, dan atur peran anggota HR perusahaan."
              : "Anggota HR perusahaan dan perannya."
          }
          {...(superAdmin
            ? {
                actions: (
                  <Button variant="primary" onClick={bukaUndang} disabled={formUndang} aria-expanded={formUndang}>
                    <Icon name="add" />
                    Undang rekan HR
                  </Button>
                ),
              }
            : {})}
        />
      </KepalaHero>
      <TautanPemulihan csrfToken={csrfToken} {...(klienPemulihan === undefined ? {} : { klien: klienPemulihan })} />

      {anggota !== null && !superAdmin && !anggota.some((a) => a.role === "super_admin" && a.status === "active") ? (
        // Perusahaan tanpa Super Admin HR aktif adalah keadaan sah (saran DBA CR-054 P2): daftar tetap tampil, tanpa aksi.
        <Alert variant="warning" title="Belum ada Super Admin HR aktif">
          Perusahaan Anda saat ini tidak memiliki Super Admin HR aktif, sehingga belum ada yang dapat mengundang,
          menonaktifkan, atau mengubah peran HR. Hubungi Ruang Sehat untuk menetapkan Super Admin HR baru. Semua menu
          kerja lain tetap dapat Anda pakai.
        </Alert>
      ) : anggota !== null && !superAdmin ? (
        <Alert variant="info" title="Tim HR dikelola Super Admin HR">
          Mengundang, menonaktifkan, dan mengubah peran HR hanya dapat dilakukan Super Admin HR perusahaan Anda (bertanda
          di daftar). Semua menu kerja lain tetap dapat Anda pakai.
        </Alert>
      ) : null}

      {formUndang && superAdmin ? (
        <form className="kp-konfirmasi" aria-labelledby="judul-undang" noValidate onSubmit={(e) => void kirimUndang(e)}>
          <h2 id="judul-undang">Undang rekan HR</h2>
          <TextField
            label="Email HR yang diundang"
            type="email"
            name="email"
            autoComplete="off"
            autoFocus
            maxLength={EMAIL_MAKS}
            required
            value={emailUndang}
            hint="Penerima mendapat tautan aktivasi (password dan TOTP) yang berlaku 24 jam dan sekali pakai."
            {...(galatEmail === null ? {} : { error: galatEmail })}
            onChange={(e) => {
              setEmailUndang(e.target.value);
              setGalatEmail(null);
            }}
          />
          <Checkbox
            label="Jadikan Super Admin HR"
            name="make_super_admin"
            checked={undangSuperAdmin}
            onChange={(e) => {
              setUndangSuperAdmin(e.target.checked);
            }}
          />
          <p className="kp-catatan">
            Super Admin HR dapat mengundang dan menonaktifkan HR, mengatur peran, serta mengubah alamat dan telepon kantor.
            Tanpa centang, HR yang diundang memakai semua menu kerja tanpa mengelola tim.
          </p>
          {galatUndang === null ? null : (
            <Alert variant="danger" title="Undangan tidak dapat dikirim">
              {galatUndang.pesan}
            </Alert>
          )}
          <div className="kp-baris-aksi">
            <Button variant="secondary" type="button" onClick={tutupUndang} disabled={undangSibuk}>
              Batal
            </Button>
            <Button variant="primary" type="submit" loading={undangSibuk} loadingLabel="Mengirim...">
              Kirim undangan
            </Button>
          </div>
        </form>
      ) : null}
      {!formUndang && galatUndang !== null ? (
        <Alert variant="danger" title="Undangan tidak dapat dikirim">
          {galatUndang.pesan}
        </Alert>
      ) : null}

      {infoUndang ? (
        <Alert variant="success" title="Undangan diproses">
          {PESAN_UNDANGAN_DIPROSES}
        </Alert>
      ) : null}
      {info === null ? null : <Alert variant="success" title="Berhasil">{info}</Alert>}
      {galat === null ? null : <Alert variant="danger" title="Daftar HR tidak dapat dimuat">{galat.pesan}</Alert>}
      {gagalAksi === null ? null : (
        <Alert variant="danger" title={JUDUL_GAGAL[gagalAksi.jenis]}>
          {gagalAksi.g.pesan}
        </Alert>
      )}

      {anggota === null && galat === null ? <Skeleton lines={4} /> : null}
      {anggota === null ? null : (
        <DataTable caption="Anggota HR perusahaan">
          <thead>
            <tr>
              <th scope="col">Nama dan email</th>
              <th scope="col" className="kp-hr-kolom-lebar">
                Peran
              </th>
              <th scope="col" className="kp-hr-kolom-lebar">
                Status
              </th>
              {superAdmin ? <th scope="col">Aksi</th> : null}
            </tr>
          </thead>
          <tbody>
            {anggota.map((a) => {
              const st = LABEL_STATUS[a.status];
              const peran = LABEL_PERAN[a.role];
              return (
                <tr key={a.corporate_member_id}>
                  <td className="kp-hr-nama">
                    {/* Nama dan email satu sel dua baris; di ponsel (< 600 px) peran dan status pindah ke sel ini dan
                        kolomnya disembunyikan (display: none, jadi tiap lencana hanya terbaca sekali), supaya Aksi
                        terlihat tanpa gulir horizontal. */}
                    <TwoLineCell
                      primary={`${namaTampil(a)}${a.is_self ? " (Anda)" : ""}`}
                      {...(namaTampil(a) === a.email ? {} : { secondary: a.email })}
                    />
                    <span className="kp-hr-lencana-ponsel">
                      <StatusBadge tone={peran.tone} label={peran.label} />
                      <StatusBadge tone={st.tone} label={st.label} />
                    </span>
                  </td>
                  <td className="kp-hr-kolom-lebar">
                    <StatusBadge tone={peran.tone} label={peran.label} />
                  </td>
                  <td className="kp-hr-kolom-lebar">
                    <StatusBadge tone={st.tone} label={st.label} />
                  </td>
                  {superAdmin ? (
                    <td>
                      <AksiBaris a={a} superAdminAktif={jumlahSuperAdminAktif(anggota)} mulai={mulai} />
                    </td>
                  ) : null}
                </tr>
              );
            })}
          </tbody>
        </DataTable>
      )}

      <Dialog
        open={konfirmasi !== null}
        role="alertdialog"
        title={konfirmasi === null ? "" : judulDialog(konfirmasi)}
        dismissible={!sibuk}
        onClose={batal}
        actions={
          konfirmasi === null ? null : (
            <>
              <Button variant="secondary" onClick={batal} disabled={sibuk}>
                Batal
              </Button>
              <Button
                variant={konfirmasi.jenis === "naikkan" ? "primary" : "destructive"}
                loading={sibuk}
                loadingLabel="Memproses..."
                onClick={() => void jalankan()}
              >
                {TOMBOL_DIALOG[konfirmasi.jenis]}
              </Button>
            </>
          )
        }
      >
        {konfirmasi === null ? null : <IsiDialog k={konfirmasi} />}
      </Dialog>
    </section>
  );
}

const TOMBOL_DIALOG: Record<Jenis, string> = {
  nonaktif: "Nonaktifkan",
  naikkan: "Jadikan Super Admin",
  turunkan: "Cabut peran",
  mundur: "Mundur",
};

function judulDialog({ jenis, a }: Konfirmasi): string {
  switch (jenis) {
    case "nonaktif":
      return `Nonaktifkan ${namaTampil(a)}?`;
    case "naikkan":
      return `Jadikan ${namaTampil(a)} Super Admin HR?`;
    case "turunkan":
      return `Cabut peran Super Admin ${namaTampil(a)}?`;
    case "mundur":
      return "Mundur dari Super Admin HR?";
  }
}

/** Usulan KEPUTUSAN-1970: setiap perubahan peran Super Admin HR diberitahukan lewat email ke semua HR aktif. */
const EMAIL_PERAN = "Semua HR aktif perusahaan akan menerima email pemberitahuan perubahan peran ini.";

function IsiDialog({ k }: { readonly k: Konfirmasi }) {
  const nama = namaTampil(k.a);
  switch (k.jenis) {
    case "nonaktif":
      return (
        <Alert variant="warning" title="Dampak penonaktifan">
          {nama} tidak dapat masuk lagi dan sesi yang terbuka diakhiri pada permintaan berikutnya.
        </Alert>
      );
    case "naikkan":
      return (
        <Alert variant="info" title="Hak Super Admin HR">
          {nama} akan dapat mengundang dan menonaktifkan HR, mengatur peran HR, serta mengubah alamat dan telepon kantor.{" "}
          {EMAIL_PERAN}
        </Alert>
      );
    case "turunkan":
      return (
        <Alert variant="warning" title="Dampak pencabutan peran">
          {nama} tetap dapat memakai semua menu kerja, tetapi tidak lagi dapat mengelola Tim HR atau mengubah kontak kantor.{" "}
          {EMAIL_PERAN}
        </Alert>
      );
    case "mundur":
      return (
        <Alert variant="warning" title="Dampak mundur">
          Anda tetap dapat memakai semua menu kerja, tetapi tidak lagi dapat mengelola Tim HR atau mengubah kontak kantor.
          Perusahaan harus tetap punya minimal satu Super Admin HR aktif. {EMAIL_PERAN}
        </Alert>
      );
  }
}

const LABEL_AKSI_PERAN: Record<AksiPeran, string> = {
  naikkan: "Jadikan Super Admin",
  turunkan: "Cabut Super Admin",
  mundur: "Mundur dari Super Admin",
};

/** Tombol aksi satu baris (hanya ditampilkan untuk Super Admin HR). */
function AksiBaris({
  a,
  superAdminAktif,
  mulai,
}: {
  readonly a: AnggotaHr;
  readonly superAdminAktif: number;
  readonly mulai: (j: Jenis, a: AnggotaHr, el: HTMLElement) => void;
}) {
  const peran = aksiPeran(a, superAdminAktif);
  const nonaktif = dapatDinonaktifkan(a);
  if (peran === null && !nonaktif) {
    if (a.is_self && a.role === "super_admin" && a.status === "active") {
      // Super Admin satu-satunya: alasan tampil sebagai teks, bukan tombol yang pasti ditolak server.
      return (
        <span className="kp-hr-catatan">
          <TwoLineCell primary="Super Admin satu-satunya" secondary="Jadikan HR lain Super Admin bila ingin mundur." />
        </span>
      );
    }
    return <SelTanpaAksi alasan="Tidak ada aksi" />;
  }
  const nama = namaTampil(a);
  return (
    <span className="kp-aksi-hr">
      {peran === null ? null : (
        <Button
          variant="text"
          aria-label={peran === "mundur" ? "Mundur dari Super Admin HR" : `${LABEL_AKSI_PERAN[peran]} ${nama}`}
          onClick={(e) => {
            mulai(peran, a, e.currentTarget);
          }}
        >
          {LABEL_AKSI_PERAN[peran]}
        </Button>
      )}
      {nonaktif ? (
        <Button
          variant="text"
          aria-label={`Nonaktifkan ${nama}`}
          onClick={(e) => {
            mulai("nonaktif", a, e.currentTarget);
          }}
        >
          Nonaktifkan
        </Button>
      ) : null}
    </span>
  );
}

/** Sel Aksi tanpa tombol: tanda pisah visual, alasannya tetap terbaca pembaca layar dan sebagai tooltip. */
function SelTanpaAksi({ alasan }: { alasan: string }) {
  return (
    <span className="kp-catatan" title={alasan}>
      <span aria-hidden="true">—</span>
      <span className="rs-sr-only">{alasan}</span>
    </span>
  );
}

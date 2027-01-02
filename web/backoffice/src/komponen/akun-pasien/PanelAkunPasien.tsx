"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, Card, Dialog, TextField } from "@rs/ui";
import { useId, useMemo, useRef, useState, type SyntheticEvent } from "react";
import { buatKlienAkunPasien, type Gagal, type KlienAkunPasien } from "../../lib/akun-pasien/klien.ts";
import {
  BATAS_ALASAN,
  LABEL_STATUS_PASIEN,
  NADA_STATUS_PASIEN,
  aksiAkun,
  aksiAturUlang,
  periksaEmail,
  ringkasAturUlang,
  waktuWib,
  type AkunPasien,
} from "../../lib/akun-pasien/model.ts";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";
import type { GalatTampil } from "../../lib/sesi.ts";

export interface PanelAkunPasienProps {
  readonly csrfToken: string;
  /**
   * Pengguna memegang sub-peran Layanan Pelanggan (dari `GET /backoffice/v1/me`): hanya mereka yang ditawari atur ulang
   * verifikasi WhatsApp (US-207 AC5). Kemudahan tampilan; API tetap menolak sub-peran lain (403).
   */
  readonly layananPelanggan?: boolean;
  /** Hanya untuk test. */
  readonly klien?: KlienAkunPasien;
}

type Cari =
  | { readonly s: "awal" }
  | { readonly s: "mencari" }
  | { readonly s: "siap"; readonly email: string; readonly akun: readonly AkunPasien[] }
  | { readonly s: "gagal"; readonly g: Gagal };

interface Aksi {
  readonly jenis: "nonaktifkan" | "nonaktifkan-lagi" | "aktifkan" | "atur-ulang";
  readonly akun: AkunPasien;
}

const nama = (a: AkunPasien): string => a.full_name ?? a.email;

/** Teks dialog per aksi (US-207 AC1 dan AC4; dampak KU-10 disebut apa adanya). */
const TEKS = {
  nonaktifkan: {
    judul: (a: AkunPasien) => `Nonaktifkan akun ${nama(a)}?`,
    deskripsi:
      "Pasien langsung keluar dari aplikasi dan tidak dapat masuk lagi sampai akunnya diaktifkan kembali. Riwayat, data kesehatan, dan audit log tetap tersimpan.",
    contoh: 'misalnya "laporan penyalahgunaan akun dari pemilik akun"',
    tombol: "Nonaktifkan akun",
    memuat: "Menonaktifkan...",
    galatJudul: "Akun belum dinonaktifkan",
    sukses: (a: AkunPasien) => `Akun ${nama(a)} dinonaktifkan. Pasien langsung keluar dari aplikasi.`,
    peringatan: null,
  },
  "nonaktifkan-lagi": {
    judul: (a: AkunPasien) => `Nonaktifkan lagi akun ${nama(a)}?`,
    deskripsi:
      "Penonaktifan sebelumnya belum tuntas, jadi sesi lama pasien belum pasti diakhiri. Akun tetap nonaktif, dan sistem kembali menutup login serta mengakhiri setiap sesi pasien.",
    contoh: 'misalnya "penonaktifan sebelumnya belum tuntas"',
    tombol: "Nonaktifkan lagi",
    memuat: "Menonaktifkan...",
    galatJudul: "Akun belum dinonaktifkan lagi",
    sukses: (a: AkunPasien) => `Penonaktifan akun ${nama(a)} diproses ulang. Akun dapat diaktifkan kembali setelah prosesnya tuntas.`,
    peringatan: null,
  },
  aktifkan: {
    judul: (a: AkunPasien) => `Aktifkan kembali akun ${nama(a)}?`,
    deskripsi:
      "Pasien dapat masuk lagi dengan password dan kode WhatsApp miliknya dalam beberapa saat. Sesi lama tidak dipulihkan, jadi pasien perlu masuk ulang.",
    contoh: 'misalnya "identitas pemilik akun sudah dikonfirmasi"',
    tombol: "Aktifkan kembali",
    memuat: "Mengaktifkan...",
    galatJudul: "Akun belum diaktifkan kembali",
    sukses: (a: AkunPasien) => `Akun ${nama(a)} aktif kembali. Pasien dapat masuk lagi dalam beberapa saat.`,
    peringatan: {
      judul: "Verifikasi identitas pemilik akun lebih dulu",
      isi: "Mengaktifkan kembali juga membuka kunci login akibat salah password berulang. Lanjutkan hanya bila identitas pemilik akun sudah diverifikasi.",
    },
  },
} as const;

/** Layar tanpa data saat API menjawab 403 (bukan Super Admin atau Layanan Pelanggan). */
function TanpaAkses() {
  return (
    <Halaman judul="Akun pasien">
      <Alert variant="warning" title="Tidak ada akses">
        Akun Anda bukan Super Admin atau Layanan Pelanggan, jadi tidak dapat mengelola akun pasien.
      </Alert>
    </Halaman>
  );
}

function DialogStatus({
  aksi,
  klien,
  onSelesai,
  onBatal,
  onKonflik,
}: {
  aksi: Aksi & { readonly jenis: Exclude<Aksi["jenis"], "atur-ulang"> };
  klien: KlienAkunPasien;
  onSelesai: (pesan: string) => void;
  onBatal: () => void;
  onKonflik: () => void;
}) {
  const id = useId();
  const t = TEKS[aksi.jenis];
  const [alasan, setAlasan] = useState("");
  const [galat, setGalat] = useState<string | null>(null);
  const [galatServer, setGalatServer] = useState<GalatTampil | null>(null);
  const [kirim, setKirim] = useState(false);
  const fokus = useRef<HTMLTextAreaElement>(null);

  const jalankan = async () => {
    if (alasan.trim() === "") {
      setGalat(`Alasan wajib diisi, ${t.contoh}.`);
      return;
    }
    setKirim(true);
    setGalat(null);
    setGalatServer(null);
    const r = aksi.jenis === "aktifkan" ? await klien.aktifkan(aksi.akun.account_id, alasan) : await klien.nonaktifkan(aksi.akun.account_id, alasan);
    setKirim(false);
    if (r.ok) {
      onSelesai(t.sukses(aksi.akun));
      return;
    }
    // Galat isian alasan dari server (422 `reason`) tampil di bawah isian alasan; galat lain lewat `PesanGalat` (bo35).
    const isianAlasan = r.isian?.["reason"];
    if (isianAlasan !== undefined) {
      setGalat(isianAlasan);
      return;
    }
    setGalatServer(r);
    if (r.status === 409 && r.kode === RC.konflikStatus) onKonflik();
  };

  return (
    <Dialog
      open
      role="alertdialog"
      title={t.judul(aksi.akun)}
      description={t.deskripsi}
      onClose={onBatal}
      dismissible={!kirim}
      initialFocusRef={fokus}
      actions={
        <>
          <Button variant="secondary" onClick={onBatal} disabled={kirim}>
            Batal
          </Button>
          <Button variant={aksi.jenis === "aktifkan" ? "primary" : "destructive"} loading={kirim} loadingLabel={t.memuat} onClick={() => void jalankan()}>
            {t.tombol}
          </Button>
        </>
      }
    >
      {t.peringatan === null ? null : (
        <Alert variant="warning" title={t.peringatan.judul}>
          {t.peringatan.isi}
        </Alert>
      )}
      <div className="rs-field">
        <label htmlFor={`${id}-a`} className="rs-field__label">
          Alasan (wajib)
        </label>
        <textarea
          id={`${id}-a`}
          ref={fokus}
          className="rs-field__input bo-textarea"
          rows={3}
          maxLength={BATAS_ALASAN}
          value={alasan}
          disabled={kirim}
          aria-invalid={galat === null ? undefined : true}
          aria-describedby={galat === null ? `${id}-h` : `${id}-h ${id}-e`}
          onChange={(e) => {
            setAlasan(e.target.value);
            setGalat(null);
          }}
        />
        <p id={`${id}-h`} className="rs-field__hint">
          Tulis tanpa data pribadi. Disimpan di akun dan terlihat oleh admin lain; jangan tulis password, kode, atau nomor kartu.
        </p>
        {galat === null ? null : (
          <p id={`${id}-e`} className="rs-field__error">
            <span aria-hidden="true" className="rs-field__error-icon">
              !
            </span>
            <span>{galat}</span>
          </p>
        )}
      </div>
      {galatServer === null ? null : (
        <Alert variant="danger" title={t.galatJudul}>
          <PesanGalat galat={galatServer} />
        </Alert>
      )}
    </Dialog>
  );
}

/**
 * Dialog atur ulang verifikasi WhatsApp (US-207 AC5). Petugas hanya mengisi alasan; tidak ada kolom nomor, kode, atau
 * password. Tautan dikirim ke email akun (ditampilkan apa adanya supaya petugas dapat memastikan pasien memegangnya).
 */
function DialogAturUlang({
  akun,
  klien,
  onSelesai,
  onBatal,
  onKonflik,
}: {
  akun: AkunPasien;
  klien: KlienAkunPasien;
  onSelesai: (pesan: string) => void;
  onBatal: () => void;
  onKonflik: () => void;
}) {
  const id = useId();
  const [alasan, setAlasan] = useState("");
  const [galat, setGalat] = useState<string | null>(null);
  const [galatServer, setGalatServer] = useState<GalatTampil | null>(null);
  const [kirim, setKirim] = useState(false);
  const fokus = useRef<HTMLTextAreaElement>(null);
  const kirimUlang = akun.factor_reset.state === "awaiting_confirmation";

  const jalankan = async () => {
    if (alasan.trim() === "") {
      setGalat('Alasan wajib diisi, misalnya "ponsel hilang dan kode pemulihan tidak tersimpan, laporan telepon".');
      return;
    }
    setKirim(true);
    setGalat(null);
    setGalatServer(null);
    const r = await klien.aturUlangVerifikasi(akun.account_id, alasan);
    setKirim(false);
    if (r.ok) {
      onSelesai(`Tautan konfirmasi dikirim ke ${akun.email} dan berlaku sampai ${waktuWib(r.data.expires_at)}. Minta pasien membuka email itu di ponselnya.`);
      return;
    }
    // Galat isian alasan dari server (422 `reason`) tampil di bawah isian alasan; galat lain lewat `PesanGalat` (bo35).
    const isianAlasan = r.isian?.["reason"];
    if (isianAlasan !== undefined) {
      setGalat(isianAlasan);
      return;
    }
    setGalatServer(r);
    if (r.status === 409 && r.kode === RC.konflikStatus) onKonflik();
  };

  return (
    <Dialog
      open
      role="alertdialog"
      title={`Atur ulang verifikasi WhatsApp ${nama(akun)}?`}
      description="Untuk pasien yang kehilangan nomor WhatsApp dan kode pemulihannya. Sistem mengirim tautan konfirmasi ke email akun, bukan ke kanal tempat pasien menghubungi Anda."
      onClose={onBatal}
      dismissible={!kirim}
      initialFocusRef={fokus}
      actions={
        <>
          <Button variant="secondary" onClick={onBatal} disabled={kirim}>
            Batal
          </Button>
          <Button loading={kirim} loadingLabel="Mengirim..." onClick={() => void jalankan()}>
            {kirimUlang ? "Kirim tautan baru" : "Kirim tautan konfirmasi"}
          </Button>
        </>
      }
    >
      <ol className="bo-daftar" aria-label="Yang terjadi">
        <li>
          Tautan sekali pakai dikirim ke <strong>{akun.email}</strong> dan berlaku 60 menit.
          {kirimUlang ? " Tautan sebelumnya tidak berlaku lagi." : ""}
        </li>
        <li>Sampai pasien membuka tautan itu, tidak ada yang berubah dan nomor lama tetap berlaku.</li>
        <li>
          Setelah dibuka, nomor lama dan kode pemulihan dihapus, pasien keluar dari semua perangkat, lalu pasien mendaftarkan nomor baru sendiri setelah
          memasukkan password akunnya.
        </li>
      </ol>
      <Alert variant="warning" title="Jangan minta kode atau password">
        Jangan pernah meminta atau menerima password, kode WhatsApp, atau kode pemulihan pasien. Pastikan pasien masih dapat membuka email di atas; bila tidak,
        ikuti prosedur verifikasi identitas.
      </Alert>
      <div className="rs-field">
        <label htmlFor={`${id}-a`} className="rs-field__label">
          Alasan (wajib)
        </label>
        <textarea
          id={`${id}-a`}
          ref={fokus}
          className="rs-field__input bo-textarea"
          rows={3}
          maxLength={BATAS_ALASAN}
          value={alasan}
          disabled={kirim}
          aria-invalid={galat === null ? undefined : true}
          aria-describedby={galat === null ? `${id}-h` : `${id}-h ${id}-e`}
          onChange={(e) => {
            setAlasan(e.target.value);
            setGalat(null);
          }}
        />
        <p id={`${id}-h`} className="rs-field__hint">
          Ringkas laporan pasien dan kanal kontaknya. Dicatat di audit log; jangan tulis nomor WhatsApp, password, atau kode.
        </p>
        {galat === null ? null : (
          <p id={`${id}-e`} className="rs-field__error">
            <span aria-hidden="true" className="rs-field__error-icon">
              !
            </span>
            <span>{galat}</span>
          </p>
        )}
      </div>
      {galatServer === null ? null : (
        <Alert variant="danger" title="Tautan belum dikirim">
          <PesanGalat galat={galatServer} />
        </Alert>
      )}
    </Dialog>
  );
}

function KartuAkun({ akun, layananPelanggan, onAksi }: { akun: AkunPasien; layananPelanggan: boolean; onAksi: (a: Aksi) => void }) {
  const aksi = aksiAkun(akun);
  const aturUlang = aksiAturUlang(akun, layananPelanggan);
  const ringkasan = ringkasAturUlang(akun.factor_reset);
  return (
    <Card>
      <article className="bo-form" aria-label={`Akun ${nama(akun)}`}>
        <div className="bo-judul-baris">
          <h2 className="bo-subjudul">{nama(akun)}</h2>
          <Badge tone={NADA_STATUS_PASIEN[akun.status]}>{LABEL_STATUS_PASIEN[akun.status]}</Badge>
        </div>
        <dl className="bo-dl">
          <dt>Email</dt>
          <dd>{akun.email}</dd>
          <dt>Terdaftar</dt>
          <dd>{waktuWib(akun.registered_at)}</dd>
          <dt>Status sejak</dt>
          <dd>{waktuWib(akun.status_changed_at)}</dd>
          {akun.status_reason === null ? null : (
            <>
              <dt>Alasan terakhir</dt>
              <dd>{akun.status_reason}</dd>
            </>
          )}
        </dl>
        <section className="bo-verifikasi-wa" aria-label="Verifikasi WhatsApp">
          <div className="bo-judul-baris">
            <h3 className="bo-subjudul">Verifikasi WhatsApp</h3>
            {ringkasan === null ? null : <Badge tone={ringkasan.nada}>{ringkasan.label}</Badge>}
          </div>
          <p className="bo-kecil">
            {ringkasan === null ? "Belum pernah diatur ulang. Gunakan bila pasien kehilangan nomor WhatsApp dan kode pemulihannya." : ringkasan.isi}
          </p>
          {aturUlang === null ? null : (
            <div className="bo-aksi">
              <Button
                variant="secondary"
                onClick={() => {
                  onAksi({ jenis: "atur-ulang", akun });
                }}
              >
                {aturUlang === "kirim-ulang" ? "Kirim tautan baru" : "Atur ulang verifikasi WhatsApp"}
              </Button>
            </div>
          )}
        </section>
        {aksi.jenis === "nonaktifkan-lagi" ? (
          <Alert variant="warning" title="Penonaktifan belum tuntas">
            Sesi lama pasien belum pasti diakhiri. Nonaktifkan lagi sebelum akun dapat diaktifkan kembali.
          </Alert>
        ) : null}
        <div className="bo-aksi">
          {aksi.jenis === "nonaktifkan" ? (
            <Button
              variant="destructive"
              onClick={() => {
                onAksi({ jenis: "nonaktifkan", akun });
              }}
            >
              Nonaktifkan akun
            </Button>
          ) : aksi.jenis === "nonaktifkan-lagi" ? (
            <Button
              variant="destructive"
              onClick={() => {
                onAksi({ jenis: "nonaktifkan-lagi", akun });
              }}
            >
              Nonaktifkan lagi
            </Button>
          ) : aksi.jenis === "aktifkan" ? (
            <Button
              onClick={() => {
                onAksi({ jenis: "aktifkan", akun });
              }}
            >
              Aktifkan kembali
            </Button>
          ) : (
            <p className="bo-kecil">{aksi.keterangan}</p>
          )}
        </div>
      </article>
    </Card>
  );
}

/**
 * Layar Akun pasien (US-207 AC1, AC4), untuk Super Admin dan Layanan Pelanggan: cari akun dengan email lengkap, lalu
 * nonaktifkan atau aktifkan kembali dengan alasan wajib. Penonaktifan langsung menutup akses pasien (KU-10); aturan
 * ditegakkan API dan layar menampilkan pesannya.
 */
export function PanelAkunPasien({ csrfToken, klien, layananPelanggan = false }: PanelAkunPasienProps) {
  const api = useMemo(() => klien ?? buatKlienAkunPasien(csrfToken), [klien, csrfToken]);
  const [email, setEmail] = useState("");
  const [galatEmail, setGalatEmail] = useState<string | null>(null);
  const [cari, setCari] = useState<Cari>({ s: "awal" });
  const [aksi, setAksi] = useState<Aksi | null>(null);
  const [pesan, setPesan] = useState<string | null>(null);

  const muat = async (alamat: string) => {
    setCari({ s: "mencari" });
    const r = await api.cari(alamat);
    setCari(r.ok ? { s: "siap", email: alamat.trim(), akun: r.data } : { s: "gagal", g: r });
  };

  const kirimCari = (e: SyntheticEvent) => {
    e.preventDefault();
    const g = periksaEmail(email);
    setGalatEmail(g);
    setPesan(null);
    if (g === null) void muat(email);
  };

  const muatUlang = () => {
    if (cari.s === "siap") void muat(cari.email);
  };

  if (cari.s === "gagal" && cari.g.status === 403 && cari.g.kode !== RC.csrfDitolak) return <TanpaAkses />;

  return (
    <Halaman
      judul="Akun pasien"
      bantu={
        <>
          Cari akun pasien dengan email lengkapnya, lalu nonaktifkan bila ada penyalahgunaan atau aktifkan kembali setelah masalahnya selesai. Layanan Pelanggan
          juga dapat mengatur ulang verifikasi WhatsApp pasien yang kehilangan nomornya. Alasan wajib diisi dan setiap perubahan dicatat di audit log.
        </>
      }
    >
      <form className="bo-cari" onSubmit={kirimCari} noValidate role="search" aria-label="Cari akun pasien">
        <TextField
          label="Email akun pasien"
          type="email"
          autoComplete="off"
          value={email}
          hint="Masukkan email lengkap. Pencarian sebagian tidak tersedia untuk melindungi data pasien."
          onChange={(e) => {
            setEmail(e.target.value);
            setGalatEmail(null);
          }}
          {...(galatEmail === null ? {} : { error: galatEmail })}
        />
        <Button type="submit" loading={cari.s === "mencari"} loadingLabel="Mencari...">
          Cari
        </Button>
      </form>
      {pesan === null ? null : (
        <Alert variant="success" title="Tersimpan">
          {pesan}
        </Alert>
      )}
      {cari.s === "gagal" ? (
        <Alert variant="danger" title="Pencarian gagal">
          <PesanGalat galat={cari.g} />
        </Alert>
      ) : null}
      {cari.s === "siap" && cari.akun.length === 0 ? (
        <p role="status" className="bo-kecil">
          Tidak ada akun pasien dengan email {cari.email}. Periksa ejaan email bersama pasien.
        </p>
      ) : null}
      {cari.s === "siap" && cari.akun.length > 0 ? (
        <section aria-label="Hasil pencarian" className="bo-form">
          {cari.akun.map((a) => (
            <KartuAkun
              key={a.account_id}
              akun={a}
              layananPelanggan={layananPelanggan}
              onAksi={(x) => {
                setPesan(null);
                setAksi(x);
              }}
            />
          ))}
        </section>
      ) : null}
      {aksi?.jenis === "atur-ulang" ? (
        <DialogAturUlang
          akun={aksi.akun}
          klien={api}
          onBatal={() => {
            setAksi(null);
          }}
          onKonflik={muatUlang}
          onSelesai={(p) => {
            setAksi(null);
            setPesan(p);
            muatUlang();
          }}
        />
      ) : aksi === null ? null : (
        <DialogStatus
          aksi={{ jenis: aksi.jenis, akun: aksi.akun }}
          klien={api}
          onBatal={() => {
            setAksi(null);
          }}
          onKonflik={muatUlang}
          onSelesai={(p) => {
            setAksi(null);
            setPesan(p);
            muatUlang();
          }}
        />
      )}
    </Halaman>
  );
}

"use client";

import { Alert, Button, Icon, PageHeader, Skeleton, StatusBadge, TextField } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState, type SyntheticEvent } from "react";
import {
  buatKlienProfil,
  type Gagal,
  type GagalPengajuan,
  type IsiPengajuan,
  type KlienProfil,
  type ProfilPerusahaan as Profil,
  type UbahKontak,
} from "../../lib/profil/klien.ts";
import {
  belumAktif,
  teksAktifKosong,
  hitungDokumenTersimpan,
  labelAsal,
  labelJenisDokumen,
  labelStatusPerusahaan,
  pengajuanTerbuka,
  tampilNpwpTersamar,
} from "../../lib/profil/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { KepalaHero } from "../KepalaHero.tsx";
import { useSaya } from "../KonteksSaya.tsx";
import { FormPengajuan, StatusPengajuan } from "./PengajuanDataLegal.tsx";

/** Batas panjang kontak kantor di kontrak (`maxLength`), sama dengan pendaftaran. */
const ALAMAT_MAKS = 500;
const TELEPON_MAKS = 32;

export interface ProfilPerusahaanProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienProfil;
  readonly arahkan?: (url: string) => void;
  /** Hanya untuk test: peran pemanggil. Di aplikasi dibaca dari data kerangka (`GET /v1/corporate/me`). */
  readonly superAdmin?: boolean;
}

/**
 * Halaman Profil perusahaan (CR-054 paket 1, hanya baca): data perusahaan yang tercatat saat pendaftaran dan
 * verifikasi, status dan sejak kapan Aktif, dokumen verifikasi (jenis dan waktu unggah, tanpa unduhan), serta jumlah
 * HR aktif. NPWP selalu tersamar dari server. CR-054 paket 2 (jawaban pemilik Q4): Super Admin HR perusahaan Aktif
 * mengubah alamat dan telepon kantor langsung dari sini (`PATCH /v1/corporate/company-profile/contact`). Bagian B:
 * nama badan usaha, NIB, dan NPWP diubah lewat pengajuan berdokumen yang diperiksa Verifikator
 * (`POST /v1/corporate/company-profile/legal-change-requests`); status pengajuan terakhir tampil untuk semua HR. HR biasa
 * hanya membaca. Tombol hanya tampilan: API Rust tetap menolak HR biasa (403). Isolasi data ditegakkan API Rust (ADR-028).
 */
export function ProfilPerusahaan({ csrfToken, klien, arahkan, superAdmin }: ProfilPerusahaanProps) {
  const api = useMemo(() => klien ?? buatKlienProfil(csrfToken), [klien, csrfToken]);
  const saya = useSaya();
  const bolehUbah = superAdmin ?? (saya.jenis === "ada" && saya.saya.hr.member_role === "super_admin");
  const [profil, setProfil] = useState<Profil | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);

  useEffect(() => {
    void (async () => {
      const h = await api.profil();
      if (h.ok) setProfil(h.data);
      else setGalat(h);
    })();
  }, [api]);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  return (
    <section aria-labelledby="judul-profil" className="kp-halaman">
      <KepalaHero ilustrasi="verifikasi">
        <PageHeader
          title="Profil perusahaan"
          titleId="judul-profil"
          description="Data perusahaan Anda yang tercatat di Ruang Sehat."
        />
      </KepalaHero>
      {galat === null ? null : (
        <Alert variant="danger" title="Profil perusahaan tidak dapat dimuat">
          {galat.pesan}
        </Alert>
      )}
      {profil === null && galat === null ? <Skeleton lines={6} /> : null}
      {profil === null ? null : (
        <IsiProfil
          p={profil}
          bolehUbah={bolehUbah && !belumAktif(profil)}
          simpan={async (isi) => {
            const h = await api.ubahKontak(isi);
            if (h.ok) setProfil({ ...profil, office_address: h.data.office_address, office_phone: h.data.office_phone });
            return h.ok ? null : h;
          }}
          ajukan={async (isi) => {
            const h = await api.ajukanPerubahan(isi);
            if (h.ok) setProfil({ ...profil, legal_change_request: h.data });
            return h.ok ? null : h;
          }}
        />
      )}
    </section>
  );
}

function IsiProfil({
  p,
  bolehUbah,
  simpan,
  ajukan,
}: {
  readonly p: Profil;
  readonly bolehUbah: boolean;
  readonly simpan: (isi: UbahKontak) => Promise<Gagal | null>;
  readonly ajukan: (isi: IsiPengajuan) => Promise<GagalPengajuan | null>;
}) {
  const [ubah, setUbah] = useState(false);
  const [berhasil, setBerhasil] = useState(false);
  const [formPengajuan, setFormPengajuan] = useState(false);
  const [terkirim, setTerkirim] = useState(false);
  const bolehAjukan = bolehUbah && !pengajuanTerbuka(p);
  const pengajuan = p.legal_change_request;
  const status = labelStatusPerusahaan(p.status);
  const tersimpan = hitungDokumenTersimpan(p.documents);
  const npwpTampil = tampilNpwpTersamar(p.npwp_masked);
  const ekorNpwp = p.npwp_masked.slice(-4);
  return (
    <>
      {belumAktif(p) ? (
        <Alert variant="info" title="Perusahaan Anda belum aktif">
          Status pemeriksaan, alasan penolakan, dan perbaikan data ada di halaman Status verifikasi.{" "}
          <Link href="/verifikasi" prefetch={false}>
            Lihat status verifikasi
          </Link>
        </Alert>
      ) : null}
      <div className="kp-dua-kolom">
        <div className="kp-kolom">
          <section aria-labelledby="judul-data-perusahaan" className="kp-panel">
            <div className="kp-panel__kepala">
              <h2 id="judul-data-perusahaan">Data perusahaan</h2>
              {bolehUbah && !ubah && !formPengajuan ? (
                <Button
                  id="tombol-ubah-kontak"
                  variant="secondary"
                  onClick={() => {
                    setBerhasil(false);
                    setUbah(true);
                  }}
                >
                  <Icon name="edit" />
                  Ubah kontak kantor
                </Button>
              ) : null}
            </div>
            {berhasil ? (
              <Alert variant="success" title="Kontak kantor diperbarui">
                Alamat dan telepon kantor baru dipakai untuk pesanan dan invoice berikutnya. Invoice yang sudah terbit tidak
                berubah.
              </Alert>
            ) : null}
            <dl className="kp-profil">
              <dt>Nama badan usaha</dt>
              <dd className="kp-profil__utama">{p.legal_name}</dd>
              <dt>NIB</dt>
              <dd className="kp-angka">{p.nib}</dd>
              <dt>NPWP</dt>
              <dd className="kp-angka">
                <span aria-hidden="true">{npwpTampil}</span>
                <span className="rs-sr-only">{`Tersamar, berakhiran ${ekorNpwp}`}</span>
              </dd>
              {ubah ? null : (
                <>
                  <dt>Alamat kantor</dt>
                  <dd>{p.office_address}</dd>
                  <dt>Telepon kantor</dt>
                  <dd className="kp-angka">{p.office_phone}</dd>
                </>
              )}
            </dl>
            {terkirim ? (
              <Alert variant="success" title="Pengajuan terkirim">
                Tim Ruang Sehat akan memeriksa data dan dokumen Anda. Semua HR aktif menerima email saat pengajuan diputuskan.
              </Alert>
            ) : null}
            {pengajuan === null || formPengajuan ? null : <StatusPengajuan pengajuan={pengajuan} />}
            {formPengajuan ? (
              <FormPengajuan
                p={p}
                kirim={ajukan}
                selesai={(ok) => {
                  setFormPengajuan(false);
                  setTerkirim(ok);
                  queueMicrotask(() => document.getElementById(ok ? "judul-pengajuan-data" : "tombol-ajukan-data")?.focus());
                }}
              />
            ) : null}
            {ubah ? (
              <FormKontak
                p={p}
                simpan={simpan}
                selesai={(ok) => {
                  setUbah(false);
                  setBerhasil(ok);
                  // Fokus kembali ke tombol pemicu setelah formulir tertutup.
                  queueMicrotask(() => document.getElementById("tombol-ubah-kontak")?.focus());
                }}
              />
            ) : null}
            <p className="kp-catatan">
              Data ini diisi saat pendaftaran dan diperiksa tim Ruang Sehat. NPWP ditampilkan tersamar.{" "}
              {bolehUbah
                ? "Sebagai Super Admin HR, Anda dapat mengubah alamat dan telepon kantor, serta mengajukan perubahan nama badan usaha, NIB, atau NPWP dengan dokumen pendukung."
                : "Alamat dan telepon kantor diubah oleh Super Admin HR perusahaan Anda, yang juga dapat mengajukan perubahan nama badan usaha, NIB, atau NPWP."}
            </p>
            {bolehAjukan && !formPengajuan && !ubah ? (
              <div className="kp-baris-aksi kp-kiri">
                <Button
                  id="tombol-ajukan-data"
                  variant="secondary"
                  onClick={() => {
                    setTerkirim(false);
                    setBerhasil(false);
                    setFormPengajuan(true);
                  }}
                >
                  <Icon name="description" />
                  Ajukan perubahan nama, NIB, atau NPWP
                </Button>
              </div>
            ) : null}
          </section>
          <section aria-labelledby="judul-dokumen-profil" className="kp-panel">
            <h2 id="judul-dokumen-profil">Dokumen verifikasi</h2>
            <p className="kp-catatan">
              {tersimpan === 0
                ? "Belum ada dokumen verifikasi yang tersimpan di Ruang Sehat."
                : `${String(tersimpan)} dari ${String(p.documents.length)} dokumen tersimpan.`}
            </p>
            <ul className="kp-profil-dokumen" aria-label="Dokumen verifikasi perusahaan">
              {p.documents.map((d) => {
                const ada = d.uploaded_at !== null && d.uploaded_at !== undefined;
                return (
                  <li key={d.kind} className="kp-profil-dokumen__butir" data-ada={ada ? "ya" : "tidak"}>
                    <span className="kp-profil-dokumen__ikon">
                      <Icon name="description" />
                    </span>
                    <span className="kp-profil-dokumen__teks">
                      <span className="kp-profil-dokumen__nama">{labelJenisDokumen(d)}</span>
                      <span className="kp-profil-dokumen__meta">
                        {ada ? `Diunggah ${formatWib(d.uploaded_at)}` : "Tidak tersimpan"}
                      </span>
                    </span>
                  </li>
                );
              })}
            </ul>
          </section>
        </div>
        <div className="kp-kolom">
          <section aria-labelledby="judul-status-profil" className="kp-panel">
            <h2 id="judul-status-profil">Status perusahaan</h2>
            <p>
              <StatusBadge tone={status.tone} label={status.label} />
            </p>
            <dl className="kp-profil kp-profil--rapat">
              <dt>Aktif sejak</dt>
              <dd>{p.active_since === null || p.active_since === undefined ? <span className="kp-tanpa-nilai">{teksAktifKosong(p)}</span> : formatWib(p.active_since)}</dd>
              <dt>Pendaftaran</dt>
              <dd>{labelAsal(p.registration_origin)}</dd>
              <dt>Pengajuan terakhir</dt>
              <dd>{formatWib(p.submitted_at)}</dd>
            </dl>
          </section>
          <section aria-labelledby="judul-tim-profil" className="kp-panel">
            <h2 id="judul-tim-profil">Tim HR</h2>
            <p className="kp-profil-angka">
              <span className="kp-profil-angka__nilai">{String(p.hr_active_count)}</span>
              <span className="kp-profil-angka__satuan">HR aktif</span>
            </p>
            <p className="kp-catatan">Undangan yang belum diaktivasi tidak dihitung.</p>
            {belumAktif(p) ? null : (
              <Link className="kp-ubin__tautan" href="/kelola-hr" prefetch={false}>
                Kelola Tim HR
                <Icon name="chevron_right" size={16} />
              </Link>
            )}
          </section>
        </div>
      </div>
    </>
  );
}

/** Formulir ubah alamat/telepon kantor (Super Admin HR). Hanya field yang berubah yang dikirim. */
function FormKontak({
  p,
  simpan,
  selesai,
}: {
  readonly p: Profil;
  readonly simpan: (isi: UbahKontak) => Promise<Gagal | null>;
  readonly selesai: (berhasil: boolean) => void;
}) {
  const [alamat, setAlamat] = useState(p.office_address);
  const [telepon, setTelepon] = useState(p.office_phone);
  const [galatAlamat, setGalatAlamat] = useState<string | null>(null);
  const [galatTelepon, setGalatTelepon] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [sibuk, setSibuk] = useState(false);

  const kirim = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (sibuk) return;
    setGalat(null);
    setInfo(null);
    const a = alamat.trim();
    const t = telepon.trim();
    const gA = a === "" ? "Alamat kantor wajib diisi." : a.length > ALAMAT_MAKS ? `Maksimal ${String(ALAMAT_MAKS)} karakter.` : null;
    const gT = t === "" ? "Telepon kantor wajib diisi." : t.length > TELEPON_MAKS ? `Maksimal ${String(TELEPON_MAKS)} karakter.` : null;
    setGalatAlamat(gA);
    setGalatTelepon(gT);
    if (gA !== null || gT !== null) return;
    const isi: UbahKontak = {
      ...(a === p.office_address ? {} : { office_address: a }),
      ...(t === p.office_phone ? {} : { office_phone: t }),
    };
    if (Object.keys(isi).length === 0) {
      setInfo("Tidak ada perubahan untuk disimpan.");
      return;
    }
    setSibuk(true);
    const g = await simpan(isi);
    setSibuk(false);
    if (g === null) selesai(true);
    else setGalat(g);
  };

  return (
    <form className="kp-konfirmasi kp-form-kontak" aria-labelledby="judul-ubah-kontak" noValidate onSubmit={(e) => void kirim(e)}>
      <h3 id="judul-ubah-kontak">Ubah kontak kantor</h3>
      <TextField
        label="Alamat kantor"
        name="office_address"
        autoComplete="street-address"
        autoFocus
        maxLength={ALAMAT_MAKS}
        required
        value={alamat}
        {...(galatAlamat === null ? {} : { error: galatAlamat })}
        onChange={(e) => {
          setAlamat(e.target.value);
          setGalatAlamat(null);
        }}
      />
      <TextField
        label="Telepon kantor"
        name="office_phone"
        type="tel"
        inputMode="tel"
        autoComplete="tel"
        maxLength={TELEPON_MAKS}
        required
        value={telepon}
        {...(galatTelepon === null ? {} : { error: galatTelepon })}
        onChange={(e) => {
          setTelepon(e.target.value);
          setGalatTelepon(null);
        }}
      />
      <p className="kp-catatan">
        Perubahan berlaku langsung dan tercatat di jejak audit. Invoice yang sudah terbit tetap memakai data lama.
      </p>
      {info === null ? null : <Alert variant="info" title="Belum disimpan">{info}</Alert>}
      {galat === null ? null : (
        <Alert variant="danger" title="Kontak kantor tidak dapat disimpan">
          {galat.pesan}
        </Alert>
      )}
      <div className="kp-baris-aksi">
        <Button
          variant="secondary"
          type="button"
          disabled={sibuk}
          onClick={() => {
            selesai(false);
          }}
        >
          Batal
        </Button>
        <Button variant="primary" type="submit" loading={sibuk} loadingLabel="Menyimpan...">
          Simpan
        </Button>
      </div>
    </form>
  );
}

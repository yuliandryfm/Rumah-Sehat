"use client";

import { Alert, Button, StatusBadge, TextField } from "@rs/ui";
import { Fragment, useRef, useState, type SyntheticEvent } from "react";
import type {
  GagalPengajuan,
  IsiPengajuan,
  JenisDokumenPengajuan,
  PengajuanDataLegal,
  ProfilPerusahaan,
} from "../../lib/profil/klien.ts";
import { daftarPerubahan, labelStatusPengajuan, periksaPengajuan, rapikanNpwp } from "../../lib/profil/model.ts";
import { ACCEPT, DOKUMEN, PETUNJUK_BERKAS, formatUkuran, formatWib, labelAlasan, periksaBerkas } from "../../lib/verifikasi/model.ts";

/** Salinan objek tanpa satu kunci (untuk membersihkan galat per isian). */
function tanpa<T extends object>(o: T, k: keyof T): T {
  return Object.fromEntries(Object.entries(o).filter(([kunci]) => kunci !== k)) as T;
}

/** Teks bantuan dokumen pendukung perubahan data (bukan teks pendaftaran). */
const BANTUAN_DOKUMEN: Record<JenisDokumenPengajuan, string> = {
  nib: "Lampirkan bila NIB atau nama badan usaha berubah.",
  npwp: "Lampirkan bila NPWP atau nama badan usaha berubah.",
  authority_proof: "Surat kuasa atau penugasan direksi untuk mengajukan perubahan ini, bila diperlukan.",
};

/**
 * Status pengajuan perubahan data legal terakhir (CR-054 paket 2 Bagian B, Q4): tampil untuk semua HR perusahaan.
 * Selama diperiksa data lama tetap berlaku dan perusahaan tetap Aktif.
 */
export function StatusPengajuan({ pengajuan }: { readonly pengajuan: PengajuanDataLegal }) {
  const status = labelStatusPengajuan(pengajuan.status);
  const perubahan = daftarPerubahan(pengajuan);
  const varian = pengajuan.status === "approved" ? "success" : pengajuan.status === "rejected" ? "warning" : "info";
  const judul =
    pengajuan.status === "approved"
      ? "Perubahan data perusahaan disetujui"
      : pengajuan.status === "rejected"
        ? "Pengajuan perubahan data ditolak"
        : "Pengajuan perubahan data sedang diperiksa";
  return (
    <section aria-labelledby="judul-pengajuan-data" className="kp-pengajuan-data" data-status={pengajuan.status}>
      <div className="kp-baris-status">
        <h3 id="judul-pengajuan-data">Pengajuan perubahan data</h3>
        <StatusBadge tone={status.tone} label={status.label} />
      </div>
      <Alert variant={varian} title={judul}>
        {pengajuan.status === "pending"
          ? "Tim Ruang Sehat memeriksa data dan dokumen Anda. Sampai disetujui, data di atas tetap berlaku dan perusahaan Anda tetap Aktif."
          : pengajuan.status === "approved"
            ? "Data baru berlaku untuk pesanan dan invoice berikutnya. Invoice yang sudah terbit tidak berubah."
            : `Alasan: ${labelAlasan(pengajuan.rejection_reason)}. Data perusahaan tidak berubah. Super Admin HR dapat mengajukan lagi dengan data dan dokumen yang sesuai.`}
      </Alert>
      <dl className="kp-profil kp-profil--rapat">
        {perubahan.map((x) => (
          <Fragment key={x.label}>
            <dt>{`${x.label} baru`}</dt>
            <dd className={x.angka ? "kp-angka" : undefined}>{x.nilai}</dd>
          </Fragment>
        ))}
        <dt>Diajukan</dt>
        <dd>{formatWib(pengajuan.submitted_at)}</dd>
        {pengajuan.decided_at === null || pengajuan.decided_at === undefined ? null : (
          <>
            <dt>Diputuskan</dt>
            <dd>{formatWib(pengajuan.decided_at)}</dd>
          </>
        )}
      </dl>
    </section>
  );
}

/**
 * Formulir pengajuan perubahan nama badan usaha, NIB, dan/atau NPWP (Super Admin HR perusahaan Aktif). Nama dan NIB
 * terisi data saat ini; NPWP diisi hanya bila berubah (NPWP tersimpan tidak pernah dikirim utuh ke peramban). Hanya field
 * yang berubah yang dikirim. Dokumen dipilih per jenis dan diunggah saat formulir dikirim.
 */
export function FormPengajuan({
  p,
  kirim,
  selesai,
}: {
  readonly p: ProfilPerusahaan;
  readonly kirim: (isi: IsiPengajuan) => Promise<GagalPengajuan | null>;
  readonly selesai: (berhasil: boolean) => void;
}) {
  const [nama, setNama] = useState(p.legal_name);
  const [nib, setNib] = useState(p.nib);
  const [npwp, setNpwp] = useState("");
  const [berkas, setBerkas] = useState<Partial<Record<JenisDokumenPengajuan, File>>>({});
  const [galatIsian, setGalatIsian] = useState<Record<string, string>>({});
  const [galatBerkas, setGalatBerkas] = useState<Partial<Record<JenisDokumenPengajuan, string>>>({});
  const [galat, setGalat] = useState<GagalPengajuan | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const ringkasan = useRef<HTMLDivElement>(null);

  const pilih = (jenis: JenisDokumenPengajuan, f: File | null) => {
    setGalatIsian((x) => tanpa(x, "documents"));
    if (f === null) {
      setBerkas((x) => tanpa(x, jenis));
      setGalatBerkas((x) => tanpa(x, jenis));
      return;
    }
    const g = periksaBerkas(f);
    setGalatBerkas((x) => {
      const sisa = tanpa(x, jenis);
      return g === null ? sisa : { ...sisa, [jenis]: g };
    });
    setBerkas((x) => {
      const sisa = tanpa(x, jenis);
      return g === null ? { ...sisa, [jenis]: f } : sisa;
    });
  };

  const kirimForm = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (sibuk) return;
    setGalat(null);
    setInfo(null);
    const dokumen = DOKUMEN.flatMap((d) => {
      const f = berkas[d.jenis];
      return f === undefined ? [] : [{ jenis: d.jenis, berkas: f }];
    });
    const g = periksaPengajuan({ nama, nib, npwp, jumlahDokumen: dokumen.length });
    setGalatIsian(g);
    if (Object.keys(g).length > 0 || Object.keys(galatBerkas).length > 0) {
      queueMicrotask(() => ringkasan.current?.focus());
      return;
    }
    const n = nama.trim();
    const b = nib.trim();
    const w = rapikanNpwp(npwp);
    const isi: IsiPengajuan = {
      ...(n === p.legal_name ? {} : { legal_name: n }),
      ...(b === p.nib ? {} : { nib: b }),
      ...(w === "" ? {} : { npwp: w }),
      dokumen,
    };
    if (isi.legal_name === undefined && isi.nib === undefined && isi.npwp === undefined) {
      setInfo("Belum ada data yang berubah. Ubah nama badan usaha, NIB, atau isi NPWP baru.");
      return;
    }
    setSibuk(true);
    const hasil = await kirim(isi);
    setSibuk(false);
    if (hasil === null) {
      selesai(true);
      return;
    }
    setGalat(hasil);
    setGalatIsian(hasil.isian);
    queueMicrotask(() => ringkasan.current?.focus());
  };

  const galatDokumen = galatIsian["documents"];
  return (
    <form className="kp-konfirmasi kp-form-kontak" aria-labelledby="judul-ajukan-data" noValidate onSubmit={(e) => void kirimForm(e)}>
      <h3 id="judul-ajukan-data">Ajukan perubahan data perusahaan</h3>
      <p className="kp-catatan">
        Perubahan diperiksa tim Ruang Sehat sebelum berlaku. Selama diperiksa, perusahaan Anda tetap Aktif dan data lama
        tetap dipakai. Invoice yang sudah terbit tidak berubah.
      </p>
      <div ref={ringkasan} tabIndex={-1}>
        {galat === null ? null : (
          <Alert variant="danger" title="Pengajuan belum terkirim">
            {galat.pesan}
          </Alert>
        )}
        {info === null ? null : (
          <Alert variant="info" title="Belum dikirim">
            {info}
          </Alert>
        )}
      </div>
      <TextField
        label="Nama badan usaha"
        name="legal_name"
        autoComplete="organization"
        autoFocus
        maxLength={200}
        required
        value={nama}
        {...(galatIsian["legal_name"] === undefined ? {} : { error: galatIsian["legal_name"] })}
        onChange={(e) => {
          setNama(e.target.value);
          setGalatIsian((x) => tanpa(x, "legal_name"));
        }}
      />
      <TextField
        label="NIB"
        name="nib"
        inputMode="numeric"
        autoComplete="off"
        maxLength={13}
        required
        hint="13 angka."
        value={nib}
        {...(galatIsian["nib"] === undefined ? {} : { error: galatIsian["nib"] })}
        onChange={(e) => {
          setNib(e.target.value);
          setGalatIsian((x) => tanpa(x, "nib"));
        }}
      />
      <TextField
        label="NPWP baru (opsional)"
        name="npwp"
        inputMode="numeric"
        autoComplete="off"
        maxLength={24}
        hint="Kosongkan bila NPWP tidak berubah. 16 angka."
        value={npwp}
        {...(galatIsian["npwp"] === undefined ? {} : { error: galatIsian["npwp"] })}
        onChange={(e) => {
          setNpwp(e.target.value);
          setGalatIsian((x) => tanpa(x, "npwp"));
        }}
      />
      <fieldset className="kp-berkas-pengajuan" aria-describedby="petunjuk-berkas-pengajuan">
        <legend>Dokumen pendukung</legend>
        <p id="petunjuk-berkas-pengajuan" className="kp-kecil">
          Lampirkan minimal satu dokumen baru yang menunjukkan perubahan. {PETUNJUK_BERKAS}
        </p>
        {DOKUMEN.map((d) => {
          const id = `berkas-pengajuan-${d.jenis}`;
          const f = berkas[d.jenis];
          const g = galatBerkas[d.jenis];
          return (
            <div key={d.jenis} className="rs-field">
              <label className="rs-field__label" htmlFor={id}>
                {d.label}
              </label>
              <p id={`${id}-bantuan`} className="rs-field__hint">
                {BANTUAN_DOKUMEN[d.jenis]}
              </p>
              <input
                id={id}
                type="file"
                accept={ACCEPT}
                className="kp-berkas"
                aria-invalid={g === undefined ? undefined : true}
                aria-describedby={[`${id}-bantuan`, g === undefined ? null : `${id}-galat`].filter(Boolean).join(" ")}
                onChange={(e) => {
                  pilih(d.jenis, e.target.files?.[0] ?? null);
                }}
              />
              {f === undefined ? null : (
                <p className="rs-field__hint">
                  Dipilih: {f.name} ({formatUkuran(f.size)})
                </p>
              )}
              {g === undefined ? null : (
                <p id={`${id}-galat`} className="rs-field__error">
                  <span aria-hidden="true" className="rs-field__error-icon">
                    !
                  </span>
                  <span>{g}</span>
                </p>
              )}
            </div>
          );
        })}
        {galatDokumen === undefined ? null : (
          <p className="rs-field__error" role="alert">
            <span aria-hidden="true" className="rs-field__error-icon">
              !
            </span>
            <span>{galatDokumen}</span>
          </p>
        )}
      </fieldset>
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
        <Button variant="primary" type="submit" loading={sibuk} loadingLabel="Mengirim...">
          Kirim pengajuan
        </Button>
      </div>
    </form>
  );
}

"use client";

import { Alert, Button, TextField } from "@rs/ui";
import { useId, useRef, useState, type SyntheticEvent } from "react";
import { KODE_CSRF_DITOLAK, KODE_EMAIL_HR_DIPAKAI, KODE_NIB_TERDAFTAR, type Gagal, type KlienPerusahaan } from "../../lib/perusahaan/klien.ts";
import {
  BATAS_FORM,
  DOKUMEN_BUAT,
  TERIMA_BERKAS,
  validasiBerkas,
  validasiForm,
  type BerkasPerusahaan,
  type IsianBuatPerusahaan,
  type JenisDokumen,
  type KolomForm,
} from "../../lib/perusahaan/model.ts";

export interface FormBuatPerusahaanProps {
  readonly api: KlienPerusahaan;
  /** 401 atau 403 selain CSRF: pemanggil menampilkan layar tanpa akses, tanpa data. */
  readonly onGalatAkses: (galat: Gagal) => void;
  /** Dipanggil setelah perusahaan dibuat (pemanggil memuat ulang antrean dan menampilkan hasil). */
  readonly onSelesai: () => void;
  readonly onBatal: () => void;
}

const KOSONG: IsianBuatPerusahaan = { legal_name: "", nib: "", npwp: "", office_address: "", office_phone: "", hr_email: "" };
const TANPA_BERKAS: BerkasPerusahaan = { nib: null, npwp: null, authority_proof: null };

interface Kolom {
  readonly nama: KolomForm;
  readonly label: string;
  readonly type?: string;
  readonly inputMode?: "numeric";
  readonly hint?: string;
}

const KOLOM_PERUSAHAAN: readonly Kolom[] = [
  { nama: "legal_name", label: "Nama badan usaha" },
  { nama: "nib", label: "NIB", inputMode: "numeric", hint: "13 angka, tanpa spasi atau tanda baca." },
  { nama: "npwp", label: "NPWP", inputMode: "numeric", hint: "16 angka NPWP badan. NPWP 15 angka lama: tambahkan angka 0 di depan." },
  { nama: "office_address", label: "Alamat kantor" },
  { nama: "office_phone", label: "Telepon kantor" },
];

const KOLOM_HR: Kolom = {
  nama: "hr_email",
  label: "Email HR pertama",
  type: "email",
  hint: "Penerima tautan aktivasi (atur password dan nomor WhatsApp untuk kode masuk) yang berlaku 24 jam dan sekali pakai. HR pertama menjadi Super Admin HR perusahaan.",
};

/** Galat per isian dari 422 server: `documents.<jenis>` ke berkas, sisanya ke kolom teks. */
function pisahGalatServer(isian: Readonly<Record<string, string>>): {
  readonly kolom: Partial<Record<KolomForm, string>>;
  readonly berkas: Partial<Record<JenisDokumen, string>>;
} {
  const kolom: Partial<Record<KolomForm, string>> = {};
  const berkas: Partial<Record<JenisDokumen, string>> = {};
  for (const [k, v] of Object.entries(isian)) {
    if (k.startsWith("documents.")) {
      const j = k.slice("documents.".length);
      if (j === "nib" || j === "npwp" || j === "authority_proof") berkas[j] = v;
    } else if (k in KOSONG) {
      kolom[k as KolomForm] = v;
    }
  }
  return { kolom, berkas };
}

/**
 * Formulir "Buat perusahaan" Verifikator (wireframe C13, US-1903 AC1/AC4). Verifikator memeriksa dokumen di luar sistem
 * setelah kesepakatan, lalu mengisi data perusahaan, melampirkan dokumen NIB, NPWP, dan bukti kewenangan HR pertama
 * (ketiganya wajib, TD-633), dan email HR pertama. Perusahaan langsung Aktif dan HR pertama menerima undangan yang
 * diproses beberapa saat kemudian. Berkas diunggah langsung ke object storage lewat slot (ADR-018) saat menyimpan; bila
 * penyimpanan gagal, berkas yang sama diunggah ulang pada percobaan berikutnya. Isian (NIB, NPWP, email) dan URL unggah
 * tidak pernah dicatat ke console. Faktor kedua realm korporat: kode WhatsApp (ADR-032), bukan TOTP.
 */
export function FormBuatPerusahaan({ api, onGalatAkses, onSelesai, onBatal }: FormBuatPerusahaanProps) {
  const uid = useId();
  const [isian, setIsian] = useState<IsianBuatPerusahaan>(KOSONG);
  const [berkas, setBerkas] = useState<BerkasPerusahaan>(TANPA_BERKAS);
  const [galatKolom, setGalatKolom] = useState<Partial<Record<KolomForm, string>>>({});
  const [galatBerkas, setGalatBerkas] = useState<Partial<Record<JenisDokumen, string>>>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const formRef = useRef<HTMLFormElement>(null);

  const ubah = (k: KolomForm, v: string) => {
    setIsian((l) => ({ ...l, [k]: v }));
    setGalatKolom((l) => ({ ...l, [k]: undefined }));
  };

  const pilihBerkas = (j: JenisDokumen, f: File | null) => {
    setBerkas((l) => ({ ...l, [j]: f }));
    setGalatBerkas((l) => ({ ...l, [j]: undefined }));
  };

  /** Fokus ke isian bergalat pertama (urut dokumen), supaya pembaca layar langsung mendengar galatnya. */
  const fokusGalat = () => {
    requestAnimationFrame(() => {
      formRef.current?.querySelector<HTMLElement>("[aria-invalid='true']")?.focus();
    });
  };

  const kirim = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (sibuk) return;
    setGalat(null);
    const g = validasiForm(isian);
    const gb = validasiBerkas(berkas);
    if (Object.keys(g).length > 0 || Object.keys(gb).length > 0) {
      setGalatKolom(g);
      setGalatBerkas(gb);
      fokusGalat();
      return;
    }
    const { nib, npwp, authority_proof } = berkas;
    if (nib === null || npwp === null || authority_proof === null) return;
    setGalatKolom({});
    setGalatBerkas({});
    setSibuk(true);
    const h = await api.buat(isian, { nib, npwp, authority_proof });
    setSibuk(false);
    if (h.ok) {
      setIsian(KOSONG);
      setBerkas(TANPA_BERKAS);
      onSelesai();
      return;
    }
    if (h.status === 401 || (h.status === 403 && h.kode !== KODE_CSRF_DITOLAK)) {
      onGalatAkses(h);
      return;
    }
    if (h.kode === KODE_NIB_TERDAFTAR) setGalatKolom({ nib: h.pesan });
    else if (h.kode === KODE_EMAIL_HR_DIPAKAI) setGalatKolom({ hr_email: h.pesan });
    else if (h.isian !== undefined && Object.keys(h.isian).length > 0) {
      const p = pisahGalatServer(h.isian);
      if (Object.keys(p.kolom).length + Object.keys(p.berkas).length === 0) setGalat(h);
      setGalatKolom(p.kolom);
      setGalatBerkas(p.berkas);
    } else setGalat(h);
    fokusGalat();
  };

  const teks = (k: Kolom) => {
    const pesan = galatKolom[k.nama];
    return (
      <TextField
        key={k.nama}
        label={k.label}
        name={k.nama}
        {...(k.type === undefined ? {} : { type: k.type })}
        {...(k.inputMode === undefined ? {} : { inputMode: k.inputMode })}
        {...(k.hint === undefined ? {} : { hint: k.hint })}
        {...(pesan === undefined ? {} : { error: pesan })}
        autoComplete="off"
        required
        maxLength={BATAS_FORM[k.nama]}
        value={isian[k.nama]}
        onChange={(ev) => {
          ubah(k.nama, ev.target.value);
        }}
      />
    );
  };

  return (
    <form ref={formRef} className="bo-form bo-form-sempit bo-form-buat" aria-labelledby="judul-buat-perusahaan" noValidate onSubmit={(e) => void kirim(e)}>
      <h2 id="judul-buat-perusahaan">Buat perusahaan</h2>
      <p className="bo-bantu">
        Untuk perusahaan yang sudah sepakat bekerja sama dan dokumennya sudah Anda periksa. Perusahaan langsung berstatus
        Aktif tanpa antrean verifikasi, dan HR pertama menerima undangan aktivasi.
      </p>
      <fieldset className="bo-fieldset" disabled={sibuk}>
        <legend className="rs-field__label">Data perusahaan</legend>
        {KOLOM_PERUSAHAAN.map(teks)}
      </fieldset>
      <fieldset className="bo-fieldset" disabled={sibuk} aria-describedby={`${uid}-dok-bantu`}>
        <legend className="rs-field__label">Dokumen perusahaan</legend>
        <p className="rs-field__hint" id={`${uid}-dok-bantu`}>
          Ketiganya wajib. JPG atau PNG paling besar 5 MiB, atau PDF paling besar 10 MiB. Dokumen tersimpan bersama data
          perusahaan dan dapat dilihat HR perusahaan; isi berkas tidak pernah masuk log atau audit trail.
        </p>
        {DOKUMEN_BUAT.map((d) => {
          const pesan = galatBerkas[d.jenis];
          const id = `${uid}-${d.jenis}`;
          const f = berkas[d.jenis];
          return (
            <div className="rs-field" key={d.jenis}>
              <label className="rs-field__label" htmlFor={id}>
                {d.label}
              </label>
              <input
                id={id}
                className="rs-field__input"
                type="file"
                accept={TERIMA_BERKAS}
                aria-invalid={pesan === undefined ? undefined : true}
                aria-describedby={`${id}-hint${pesan === undefined ? "" : ` ${id}-galat`}`}
                onChange={(ev) => {
                  pilihBerkas(d.jenis, ev.target.files?.[0] ?? null);
                }}
              />
              <p className="rs-field__hint" id={`${id}-hint`}>
                {f === null ? d.hint : `Terpilih: ${f.name}`}
              </p>
              {pesan === undefined ? null : (
                <p className="rs-field__error" id={`${id}-galat`}>
                  <span aria-hidden="true" className="rs-field__error-icon">
                    !
                  </span>
                  <span>{pesan}</span>
                </p>
              )}
            </div>
          );
        })}
      </fieldset>
      <fieldset className="bo-fieldset" disabled={sibuk}>
        <legend className="rs-field__label">HR pertama</legend>
        {teks(KOLOM_HR)}
      </fieldset>
      {galat === null ? null : (
        <Alert variant="danger" title="Perusahaan tidak dapat dibuat">
          {galat.pesan}
        </Alert>
      )}
      <div className="bo-aksi">
        <Button variant="primary" type="submit" loading={sibuk} loadingLabel="Mengunggah dokumen dan menyimpan...">
          Buat perusahaan
        </Button>
        <Button variant="text" type="button" onClick={onBatal} disabled={sibuk}>
          Batal
        </Button>
      </div>
    </form>
  );
}

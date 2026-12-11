"use client";

import { Alert, Button, Checkbox, Icon, RadioCard, RadioCardGroup, TextField } from "@rs/ui";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useId, useMemo, useRef, useState } from "react";
import { buatKlienPendaftaranRekanan, type Gagal, type KlienPendaftaranRekanan } from "../../lib/pendaftaran-rekanan/klien.ts";
import {
  BATAS,
  JENIS_BERKAS,
  JENIS_REKANAN,
  MAKS_DOKUMEN,
  SUMBER_SISTEM,
  ZONA_WAKTU,
  validasiPendaftaran,
  type GalatIsianForm,
  type IsianDokumen,
  type IsianPendaftaran,
  type KolomTeks,
} from "../../lib/pendaftaran-rekanan/model.ts";
import { Halaman } from "../Halaman.tsx";

export interface FormPendaftaranRekananProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPendaftaranRekanan;
}

let urutKunci = 0;
const dokumenBaru = (): IsianDokumen => {
  urutKunci += 1;
  return { kunci: `dok-${String(urutKunci)}`, berkas: null, nomor: "", terbit: "", berakhir: "" };
};

const AWAL = (): IsianPendaftaran => ({
  legal_name: "",
  display_name: "",
  partner_type: "",
  also_outlet: false,
  address_line: "",
  province_name: "",
  city_name: "",
  postal_code: "",
  time_zone: "",
  system_source: "",
  dokumen: [dokumenBaru()],
});

function GalatAlert({ galat }: { readonly galat: Gagal | null }) {
  if (galat === null) return null;
  return (
    <Alert variant="danger" title="Pendaftaran belum tersimpan">
      {galat.pesan}
    </Alert>
  );
}

/**
 * Formulir pendaftaran rekanan oleh Verifikator (US-205 AC1, design guideline D-C04 butir 2): identitas dan jenis
 * (klinik dapat sekaligus outlet), alamat dan zona waktu, sumber sistem, dokumen izin usaha. Rekening penerima tidak
 * diisi di sini: dimasukkan Keuangan di menu Keuangan rekanan dan berlaku setelah disetujui Verifikator lain (US-1923).
 * Isian tidak pernah dicatat ke console; berkas diunggah lewat URL bertanda tangan dan isinya diperiksa server.
 */
export function FormPendaftaranRekanan({ csrfToken, klien }: FormPendaftaranRekananProps) {
  const api = useMemo(() => klien ?? buatKlienPendaftaranRekanan(csrfToken), [klien, csrfToken]);
  const router = useRouter();
  const idBerkas = useId();
  const ringkasan = useRef<HTMLDivElement>(null);
  const [isian, setIsian] = useState<IsianPendaftaran>(AWAL);
  const [gi, setGi] = useState<GalatIsianForm>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  const ubah = <K extends keyof IsianPendaftaran>(k: K, v: IsianPendaftaran[K]) => {
    setIsian((l) => ({ ...l, [k]: v }));
    setGi((l) => Object.fromEntries(Object.entries(l).filter(([kunci]) => kunci !== k)));
  };
  const ubahDokumen = (n: number, perubahan: Partial<IsianDokumen>) => {
    setIsian((l) => ({ ...l, dokumen: l.dokumen.map((d, i) => (i === n ? { ...d, ...perubahan } : d)) }));
    // Galat isian dokumen ini (dan galat "minimal satu dokumen") hilang begitu isiannya diubah.
    const awalan = `license_documents[${String(n)}].`;
    setGi((l) => Object.fromEntries(Object.entries(l).filter(([k]) => !k.startsWith(awalan) && k !== "license_documents")));
  };
  const galatDok = (n: number, f: string) => gi[`license_documents[${String(n)}].${f}`];

  const kirim = async () => {
    if (sibuk) return;
    setGalat(null);
    const g = validasiPendaftaran(isian);
    setGi(g);
    if (Object.keys(g).length > 0) {
      ringkasan.current?.focus();
      return;
    }
    if (isian.partner_type === "" || isian.system_source === "") return;
    setSibuk(true);
    const t = (v: string) => (v.trim() === "" ? null : v.trim());
    const h = await api.daftarkan({
      legal_name: isian.legal_name.trim(),
      display_name: isian.display_name.trim(),
      partner_type: isian.partner_type,
      also_outlet: isian.partner_type === "clinic" && isian.also_outlet,
      address_line: isian.address_line.trim(),
      province_name: isian.province_name.trim(),
      city_name: isian.city_name.trim(),
      postal_code: t(isian.postal_code),
      time_zone: isian.time_zone,
      system_source: isian.system_source,
      dokumen: isian.dokumen.flatMap((d) => (d.berkas === null ? [] : [{ berkas: d.berkas, nomor: t(d.nomor), terbit: t(d.terbit), berakhir: t(d.berakhir) }])),
    });
    setSibuk(false);
    if (h.ok) {
      router.push(`/pendaftaran-rekanan/${h.data.partner_id}?baru=1`);
      return;
    }
    const dariServer: Record<string, string> = {};
    for (const e of h.isian) dariServer[e.field] = e.message;
    setGi(dariServer);
    setGalat(h);
    ringkasan.current?.focus();
  };

  const teks = (k: KolomTeks, label: string, hint?: string) => (
    <TextField
      label={label}
      name={k}
      autoComplete="off"
      maxLength={BATAS[k]}
      value={isian[k]}
      onChange={(e) => { ubah(k, e.target.value); }}
      {...(hint === undefined ? {} : { hint })}
      {...(gi[k] === undefined ? {} : { error: gi[k] })}
    />
  );
  const jumlahGalat = Object.keys(gi).length;

  return (
    <Halaman
      judul="Daftarkan rekanan"
      remah={
        <Link href="/pendaftaran-rekanan" prefetch={false}>
          Pendaftaran rekanan
        </Link>
      }
      bantu="Rekanan tersimpan dengan status Menunggu verifikasi. Rekanan belum tampil untuk pasien sampai dokumen disetujui, margin diatur, dan integrasi Aktif."
    >
      <form
        className="bo-form bo-form-rekanan"
        noValidate
        aria-label="Formulir pendaftaran rekanan"
        onSubmit={(e) => {
          e.preventDefault();
          void kirim();
        }}
      >
        <div ref={ringkasan} tabIndex={-1} className="bo-fokus-ringkas">
          <GalatAlert galat={galat} />
          {galat === null && jumlahGalat > 0 ? (
            <Alert variant="danger" title="Periksa isian yang ditandai">
              {`${String(jumlahGalat)} isian perlu diperbaiki sebelum disimpan.`}
            </Alert>
          ) : null}
        </div>

        <section className="bo-bagian" aria-labelledby="rek-identitas">
          <h2 id="rek-identitas">Identitas rekanan</h2>
          <div className="bo-grid-2">
            {teks("legal_name", "Nama badan usaha", "Sesuai dokumen izin usaha.")}
            {teks("display_name", "Nama tampil", "Nama yang dilihat pasien dan HR perusahaan.")}
          </div>
          <RadioCardGroup legend="Jenis rekanan" {...(gi["partner_type"] === undefined ? {} : { error: gi["partner_type"] })}>
            {JENIS_REKANAN.map((j) => (
              <RadioCard
                key={j.nilai}
                name="partner_type"
                value={j.nilai}
                title={j.label}
                description={j.ket}
                checked={isian.partner_type === j.nilai}
                onChange={() => {
                  ubah("partner_type", j.nilai);
                  if (j.nilai !== "clinic") ubah("also_outlet", false);
                }}
              />
            ))}
          </RadioCardGroup>
          {isian.partner_type === "clinic" ? (
            <Checkbox
              label="Klinik ini juga menjual obat bebas atau produk kesehatan (sekaligus outlet)"
              checked={isian.also_outlet}
              onChange={(e) => { ubah("also_outlet", e.target.checked); }}
              {...(gi["also_outlet"] === undefined ? {} : { error: gi["also_outlet"] })}
            />
          ) : null}
        </section>

        <section className="bo-bagian" aria-labelledby="rek-alamat">
          <h2 id="rek-alamat">Alamat dan zona waktu</h2>
          {teks("address_line", "Alamat usaha")}
          <div className="bo-grid-2">
            {teks("province_name", "Provinsi")}
            {teks("city_name", "Kota/kabupaten")}
          </div>
          <div className="bo-grid-2">
            {teks("postal_code", "Kode pos (opsional)")}
          </div>
          <RadioCardGroup legend="Zona waktu usaha" className="bo-pilihan-3" {...(gi["time_zone"] === undefined ? {} : { error: gi["time_zone"] })}>
            {ZONA_WAKTU.map((z) => (
              <RadioCard
                key={z.nilai}
                name="time_zone"
                value={z.nilai}
                title={z.label}
                description={z.ket}
                checked={isian.time_zone === z.nilai}
                onChange={() => { ubah("time_zone", z.nilai); }}
              />
            ))}
          </RadioCardGroup>
        </section>

        <section className="bo-bagian" aria-labelledby="rek-sumber">
          <h2 id="rek-sumber">Sumber sistem</h2>
          <RadioCardGroup legend="Data layanan rekanan berasal dari" {...(gi["system_source"] === undefined ? {} : { error: gi["system_source"] })}>
            {SUMBER_SISTEM.map((s) => (
              <RadioCard
                key={s.nilai}
                name="system_source"
                value={s.nilai}
                title={s.label}
                description={s.ket}
                checked={isian.system_source === s.nilai}
                onChange={() => { ubah("system_source", s.nilai); }}
              />
            ))}
          </RadioCardGroup>
        </section>

        <section className="bo-bagian" aria-labelledby="rek-dokumen">
          <h2 id="rek-dokumen">Dokumen izin usaha</h2>
          <p className="bo-bantu">
            PDF, JPG, atau PNG (foto paling besar 5 MB, PDF 10 MB). Daftar dokumen wajib per jenis rekanan belum ditetapkan, jadi lampirkan dokumen izin usaha
            yang dimiliki rekanan. Hanya Verifikator yang dapat membuka dokumen.
          </p>
          {gi["license_documents"] === undefined ? null : (
            <p className="rs-field__error" role="alert">
              <span aria-hidden="true" className="rs-field__error-icon">
                !
              </span>
              <span>{gi["license_documents"]}</span>
            </p>
          )}
          <ol className="bo-dok-daftar">
            {isian.dokumen.map((d, n) => {
              const idInput = `${idBerkas}-${d.kunci}`;
              const galatBerkas = galatDok(n, "upload_slot_id");
              return (
                <li key={d.kunci} className="bo-fieldset">
                  <div className="bo-judul-baris">
                    <h3>Dokumen {n + 1}</h3>
                    {isian.dokumen.length > 1 ? (
                      <Button
                        variant="text"
                        type="button"
                        aria-label={`Hapus dokumen ${String(n + 1)}`}
                        onClick={() => { ubah("dokumen", isian.dokumen.filter((_, i) => i !== n)); }}
                      >
                        <Icon name="delete" size={18} />
                        Hapus
                      </Button>
                    ) : null}
                  </div>
                  <div className="rs-field">
                    <label className="rs-field__label" htmlFor={idInput}>
                      Berkas dokumen
                    </label>
                    <input
                      id={idInput}
                      className="rs-field__input"
                      type="file"
                      accept={JENIS_BERKAS}
                      aria-invalid={galatBerkas === undefined ? undefined : true}
                      aria-describedby={galatBerkas === undefined ? undefined : `${idInput}-galat`}
                      onChange={(e) => { ubahDokumen(n, { berkas: e.target.files?.[0] ?? null }); }}
                    />
                    {galatBerkas === undefined ? null : (
                      <p className="rs-field__error" id={`${idInput}-galat`}>
                        <span aria-hidden="true" className="rs-field__error-icon">
                          !
                        </span>
                        <span>{galatBerkas}</span>
                      </p>
                    )}
                  </div>
                  <div className="bo-baris-2 bo-baris-2--tiga">
                    <TextField
                      label="Nomor dokumen (opsional)"
                      autoComplete="off"
                      maxLength={BATAS.document_number}
                      value={d.nomor}
                      onChange={(e) => { ubahDokumen(n, { nomor: e.target.value }); }}
                      {...(galatDok(n, "document_number") === undefined ? {} : { error: galatDok(n, "document_number") })}
                    />
                    <TextField
                      label="Tanggal terbit (opsional)"
                      type="date"
                      value={d.terbit}
                      onChange={(e) => { ubahDokumen(n, { terbit: e.target.value }); }}
                      {...(galatDok(n, "issued_on") === undefined ? {} : { error: galatDok(n, "issued_on") })}
                    />
                    <TextField
                      label="Berlaku sampai (opsional)"
                      type="date"
                      value={d.berakhir}
                      onChange={(e) => { ubahDokumen(n, { berakhir: e.target.value }); }}
                      {...(galatDok(n, "expires_on") === undefined ? {} : { error: galatDok(n, "expires_on") })}
                    />
                  </div>
                </li>
              );
            })}
          </ol>
          {isian.dokumen.length < MAKS_DOKUMEN ? (
            <div>
              <Button variant="secondary" type="button" onClick={() => { ubah("dokumen", [...isian.dokumen, dokumenBaru()]); }}>
                <Icon name="add" size={18} />
                Tambah dokumen
              </Button>
            </div>
          ) : (
            <p className="bo-bantu">{`Paling banyak ${String(MAKS_DOKUMEN)} dokumen per pendaftaran.`}</p>
          )}
        </section>

        <section className="bo-bagian" aria-labelledby="rek-rekening">
          <h2 id="rek-rekening">Rekening penerima</h2>
          <Alert variant="info" title="Diisi Keuangan setelah rekanan terdaftar">
            Rekening penerima dimasukkan Keuangan di menu Keuangan rekanan, lalu berlaku setelah disetujui Verifikator lain. Nomor rekening hanya tampil 4
            digit terakhir.
          </Alert>
        </section>

        <div className="bo-tombol-baris">
          <Link className="rs-btn rs-btn--secondary" href="/pendaftaran-rekanan" prefetch={false}>
            Batal
          </Link>
          <Button type="submit" loading={sibuk} loadingLabel="Mengunggah dan menyimpan...">
            Simpan pendaftaran
          </Button>
        </div>
      </form>
    </Halaman>
  );
}

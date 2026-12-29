"use client";

import { Alert, Badge, Button, Checkbox, Skeleton, TextField, RingkasPonsel } from "@rs/ui";
import { useCallback, useEffect, useMemo, useState, type SyntheticEvent } from "react";
import { buatKlienKatalog, type Gagal, type KlienKatalog } from "../../lib/katalog/klien.ts";
import {
  HARGA_MAKS,
  PESERTA_MAKS,
  formatRupiah,
  labelJenisPaket,
  teksKapasitas,
  uraiHarga,
  uraiPeserta,
  type JenisLayanan,
  type LayananRekanan,
  type RekananPilihan,
} from "../../lib/katalog/model.ts";
import { DialogAlasan } from "../cms/DialogAlasan.tsx";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface PanelLayananRekananProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienKatalog;
}

/**
 * Layanan dan harga rekanan saat onboarding (KEPUTUSAN-547): Super Admin memilih jenis layanan dari master
 * untuk satu rekanan dan mengisi harga rekanan per peserta serta peserta minimum dan maksimum. Harga berlaku segera; perubahan harga menambah riwayat.
 * Harga ke HR dihitung server (harga rekanan + margin); margin bukan urusan layar ini dan tidak ditampilkan.
 * Harga per peserta (KEPUTUSAN-736, mengganti KEPUTUSAN-575); peserta minimum dan maksimum per paket (KEPUTUSAN-576). Otorisasi tetap di API.
 */
export function PanelLayananRekanan({ csrfToken, klien }: PanelLayananRekananProps) {
  const api = useMemo(() => klien ?? buatKlienKatalog(csrfToken), [klien, csrfToken]);
  const [rekanan, setRekanan] = useState<readonly RekananPilihan[] | null>(null);
  const [master, setMaster] = useState<readonly JenisLayanan[]>([]);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [partnerId, setPartnerId] = useState("");
  const [layanan, setLayanan] = useState<readonly LayananRekanan[] | null>(null);
  const [jenisId, setJenisId] = useState("");
  const [harga, setHarga] = useState("");
  const [pesertaMin, setPesertaMin] = useState("");
  const [pesertaMaks, setPesertaMaks] = useState("");
  const [galatPeserta, setGalatPeserta] = useState<string | null>(null);
  const [onsite, setOnsite] = useState(false);
  const [galatHarga, setGalatHarga] = useState<string | null>(null);
  const [galatJenis, setGalatJenis] = useState<string | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [cabut, setCabut] = useState<LayananRekanan | null>(null);

  useEffect(() => {
    void (async () => {
      const [r, m] = await Promise.all([api.daftarRekanan(), api.daftarJenis()]);
      if (!r.ok) {
        setGalatMuat(r);
        return;
      }
      if (!m.ok) {
        setGalatMuat(m);
        return;
      }
      setRekanan(r.data);
      setMaster(m.data);
    })();
  }, [api]);

  const muatLayanan = useCallback(
    async (id: string) => {
      const h = await api.layananRekanan(id);
      if (h.ok) {
        setLayanan(h.data);
        setGalatAksi(null);
      } else {
        setLayanan(null);
        setGalatAksi(h);
      }
    },
    [api],
  );

  const pilihRekanan = (id: string) => {
    setPartnerId(id);
    setLayanan(null);
    setJenisId("");
    setHarga("");
    setPesertaMin("");
    setPesertaMaks("");
    setGalatPeserta(null);
    setOnsite(false);
    setGalatHarga(null);
    setGalatJenis(null);
    setGalatAksi(null);
    setInfo(null);
    if (id !== "") void muatLayanan(id);
  };

  const mulaiUbah = (l: LayananRekanan) => {
    setJenisId(l.service_type_id);
    setHarga(l.price_idr === null || l.price_idr === undefined ? "" : String(l.price_idr));
    setPesertaMin(l.min_participants === null || l.min_participants === undefined ? "" : String(l.min_participants));
    setPesertaMaks(l.max_participants === null || l.max_participants === undefined ? "" : String(l.max_participants));
    setGalatPeserta(null);
    setOnsite(l.onsite_available);
    setGalatHarga(null);
    setGalatJenis(null);
    setInfo(null);
  };

  const kirim = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (sibuk || partnerId === "") return;
    const nilai = uraiHarga(harga);
    setGalatJenis(jenisId === "" ? "Pilih jenis layanan." : null);
    setGalatHarga(
      nilai === null
        ? `Harga harus bilangan bulat Rupiah antara 0 dan ${formatRupiah(HARGA_MAKS)}, misalnya 250000.`
        : null,
    );
    const min = uraiPeserta(pesertaMin);
    const maks = uraiPeserta(pesertaMaks);
    setGalatPeserta(
      min === null || maks === null
        ? `Isi peserta minimum dan maksimum berupa bilangan bulat 1 sampai ${formatPeserta(PESERTA_MAKS)}.`
        : maks < min
          ? "Peserta maksimum tidak boleh lebih kecil dari peserta minimum."
          : null,
    );
    if (jenisId === "" || nilai === null || min === null || maks === null || maks < min) return;
    setSibuk(true);
    setGalatAksi(null);
    setInfo(null);
    const h = await api.isiLayanan(partnerId, jenisId, nilai, min, maks, onsite);
    setSibuk(false);
    if (!h.ok) {
      setGalatAksi(h);
      return;
    }
    setInfo(`Layanan tersimpan dengan harga rekanan ${formatRupiah(nilai)}.`);
    setJenisId("");
    setHarga("");
    setPesertaMin("");
    setPesertaMaks("");
    setOnsite(false);
    await muatLayanan(partnerId);
  };

  const cabutSekarang = async (alasan: string) => {
    if (cabut === null) return;
    setSibuk(true);
    const h = await api.cabutLayanan(partnerId, cabut.service_type_id, alasan);
    setSibuk(false);
    setCabut(null);
    if (!h.ok) {
      setGalatAksi(h);
      return;
    }
    setInfo("Layanan dicabut dan tidak lagi tampil di katalog.");
    await muatLayanan(partnerId);
  };

  const terpilih = rekanan?.find((r) => r.partner_id === partnerId) ?? null;

  return (
    <Halaman
      judul="Layanan dan harga rekanan"
      bantu={
        <>
          Pilih layanan yang disediakan rekanan dan isi harga dari rekanan. Harga yang dilihat HR dihitung otomatis dari
          harga ini.
        </>
      }
    >

      {galatMuat === null ? null : <Alert variant="danger" title="Data tidak dapat dimuat"><PesanGalat galat={galatMuat} /></Alert>}
      {rekanan === null && galatMuat === null ? <Skeleton lines={3} /> : null}
      {rekanan === null ? null : rekanan.length === 0 ? (
        <Alert variant="info" title="Belum ada rekanan">
          Rekanan belum terdaftar. Pendaftaran rekanan dilakukan lebih dulu, lalu layanan dan harganya diisi di sini.
        </Alert>
      ) : (
        <div className="rs-field">
          <label className="rs-field__label" htmlFor="pilih-rekanan">
            Rekanan
          </label>
          <select
            id="pilih-rekanan"
            className="rs-field__input"
            value={partnerId}
            onChange={(e) => {
              pilihRekanan(e.target.value);
            }}
          >
            <option value="">Pilih rekanan</option>
            {rekanan.map((r) => (
              <option key={r.partner_id} value={r.partner_id}>
                {r.display_name} ({r.city_name})
              </option>
            ))}
          </select>
        </div>
      )}

      {info === null ? null : <Alert variant="success" title="Berhasil">{info}</Alert>}
      {galatAksi === null ? null : <Alert variant="danger" title="Tidak dapat diproses"><PesanGalat galat={galatAksi} /></Alert>}

      {terpilih === null || terpilih.margin_configured ? null : (
        <Alert variant="warning" title="Rekanan belum tampil di katalog HR">
          Rekanan ini belum punya margin, jadi layanannya belum tampil di katalog perusahaan. Margin diatur oleh
          Keuangan.
        </Alert>
      )}

      {terpilih === null ? null : (
        <>
          <form className="bo-form" aria-labelledby="judul-form-layanan" noValidate onSubmit={(e) => void kirim(e)}>
            <h2 id="judul-form-layanan">Pilih layanan dan isi harga</h2>
            <div className="rs-field">
              <label className="rs-field__label" htmlFor="pilih-jenis">
                Jenis layanan
              </label>
              <select
                id="pilih-jenis"
                className="rs-field__input"
                value={jenisId}
                aria-invalid={galatJenis === null ? undefined : true}
                onChange={(e) => {
                  setJenisId(e.target.value);
                  setGalatJenis(null);
                }}
              >
                <option value="">Pilih jenis layanan</option>
                {master.map((j) => (
                  <option key={j.service_type_id} value={j.service_type_id}>
                    {j.name}
                  </option>
                ))}
              </select>
              {galatJenis === null ? null : <p className="rs-field__error">{galatJenis}</p>}
            </div>
            <TextField
              label="Harga rekanan per peserta (Rupiah)"
              name="harga"
              inputMode="numeric"
              autoComplete="off"
              maxLength={16}
              required
              value={harga}
              hint="Harga untuk satu peserta, bukan untuk seluruh kegiatan; bilangan bulat tanpa desimal, misalnya 250000. Berlaku segera setelah disimpan."
              {...(galatHarga === null ? {} : { error: galatHarga })}
              onChange={(e) => {
                setHarga(e.target.value);
                setGalatHarga(null);
              }}
            />
            <div className="bo-filter-baris">
              <TextField
                label="Peserta minimum per paket"
                name="peserta-min"
                inputMode="numeric"
                autoComplete="off"
                maxLength={7}
                required
                value={pesertaMin}
                onChange={(e) => {
                  setPesertaMin(e.target.value);
                  setGalatPeserta(null);
                }}
              />
              <TextField
                label="Peserta maksimum per paket"
                name="peserta-maks"
                inputMode="numeric"
                autoComplete="off"
                maxLength={7}
                required
                value={pesertaMaks}
                {...(galatPeserta === null ? {} : { error: galatPeserta })}
                onChange={(e) => {
                  setPesertaMaks(e.target.value);
                  setGalatPeserta(null);
                }}
              />
            </div>
            <Checkbox
              label="Dapat melayani di lokasi perusahaan (on-site)"
              checked={onsite}
              onChange={(e) => {
                setOnsite(e.target.checked);
              }}
            />
            <div className="bo-aksi">
              <Button variant="primary" type="submit" loading={sibuk} loadingLabel="Menyimpan...">
                Simpan layanan
              </Button>
            </div>
          </form>

          {layanan === null && galatAksi === null ? <Skeleton lines={3} /> : null}
          {layanan === null ? null : layanan.length === 0 ? (
            <Alert variant="info" title="Belum ada layanan">
              Rekanan ini belum memilih layanan. Pilih jenis layanan dan isi harganya lewat formulir di atas.
            </Alert>
          ) : (
            <div className="bo-tabel-bungkus">
              {/* Ponsel (TD-1542): varian aksi-bawah; harga, jenis paket, on-site, dan kapasitas berlabel di bawah nama. */}
              <table className="bo-tabel rs-tabel-ringkas rs-tabel-ringkas--aksi-bawah">
                <caption>Layanan {terpilih.display_name}</caption>
                <thead>
                  <tr>
                    <th scope="col">Layanan</th>
                    <th scope="col" className="rs-kol-lebar">
                      Jenis paket korporat
                    </th>
                    <th scope="col" className="rs-kol-lebar">
                      On-site
                    </th>
                    <th scope="col" className="rs-kol-lebar">
                      Harga rekanan per peserta
                    </th>
                    <th scope="col" className="rs-kol-lebar">
                      Peserta
                    </th>
                    <th scope="col">Aksi</th>
                  </tr>
                </thead>
                <tbody>
                  {layanan.map((l) => {
                    const harga =
                      l.price_idr === null || l.price_idr === undefined ? <Badge tone="warning">Belum ada harga</Badge> : formatRupiah(l.price_idr);
                    return (
                    <tr key={l.offer_id}>
                      <td className="rs-sel-utama">
                        {l.name}
                        <RingkasPonsel
                          butir={[
                            { label: "Harga per peserta", nilai: harga, penuh: true },
                            { label: "Jenis paket", nilai: labelJenisPaket(l.package_kind), penuh: true },
                            { label: "On-site", nilai: l.onsite_available ? "Ya" : "Tidak" },
                            { label: "Peserta", nilai: teksKapasitas(l.min_participants, l.max_participants) },
                          ]}
                        />
                      </td>
                      <td className="rs-kol-lebar">{labelJenisPaket(l.package_kind)}</td>
                      <td className="rs-kol-lebar">{l.onsite_available ? "Ya" : "Tidak"}</td>
                      <td className="rs-kol-lebar">{harga}</td>
                      <td className="rs-kol-lebar">{teksKapasitas(l.min_participants, l.max_participants)}</td>
                      <td className="rs-sel-aksi">
                        <div className="bo-aksi">
                          <Button
                            variant="secondary"
                            aria-label={`Ubah harga ${l.name}`}
                            onClick={() => {
                              mulaiUbah(l);
                            }}
                          >
                            Ubah harga
                          </Button>
                          <Button
                            variant="secondary"
                            aria-label={`Cabut ${l.name}`}
                            onClick={() => {
                              setGalatAksi(null);
                              setInfo(null);
                              setCabut(l);
                            }}
                          >
                            Cabut
                          </Button>
                        </div>
                      </td>
                    </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}

      {cabut === null ? null : (
        <DialogAlasan
          judul={`Cabut ${cabut.name}?`}
          penjelasan="Layanan ini tidak lagi tampil di katalog HR untuk rekanan ini. Riwayat harga tetap tersimpan untuk jejak audit."
          labelAksi="Cabut layanan"
          sibuk={sibuk}
          onBatal={() => {
            setCabut(null);
          }}
          onKirim={(alasan) => void cabutSekarang(alasan)}
        />
      )}
    </Halaman>
  );
}

function formatPeserta(n: number): string {
  return String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ".");
}

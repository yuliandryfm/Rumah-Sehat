"use client";

import { Alert, Badge, Button, Card, Dialog, Icon } from "@rs/ui";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { RC } from "@rs/api-client";
import { buatKlienPendaftaranRekanan, type DetailPendaftaran, type Gagal, type KlienPendaftaranRekanan } from "../../lib/pendaftaran-rekanan/klien.ts";
import {
  identitasBerubah,
  isianDariDetail,
  kembaliKeVerifikasi,
  kolomTerkunci,
  labelJenis,
  statusRekanan,
  tanpaPerubahan,
  validasiDataRekanan,
  type GalatIsianForm,
  type IsianDataRekanan,
} from "../../lib/pendaftaran-rekanan/model.ts";
import { Halaman } from "../Halaman.tsx";
import { BagianDataRekanan } from "./BagianDataRekanan.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface FormUbahRekananProps {
  readonly csrfToken: string;
  readonly partnerId: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPendaftaranRekanan;
}

type Pemberitahuan = { readonly jenis: "galat"; readonly g: Gagal } | { readonly jenis: "sama" } | null;

/**
 * Ubah data rekanan oleh Verifikator. Menunggu verifikasi (TD-656): nama, jenis, alamat, zona waktu, dan sumber sistem,
 * dengan bagian dan aturan yang sama dengan formulir daftar; bila nama badan usaha atau jenis berubah, dokumen izin
 * yang sudah disetujui kembali ke Menunggu pemeriksaan (KEPUTUSAN-1824) dan layar menjelaskannya sebelum disimpan.
 * Aktif (KEPUTUSAN-1823, KEPUTUSAN-1832): nama tampil, alamat, dan zona waktu langsung tersimpan; nama badan usaha dan
 * jenis rekanan (`reverification_fields` server) juga dapat diubah, tetapi layar memperingatkan sejak isian berubah
 * bahwa rekanan kembali ke Menunggu verifikasi, lalu meminta konfirmasi di dialog sebelum mengirim
 * `confirm_reverification`. Sumber sistem tampil terkunci. Field yang dapat diubah berasal dari `editable_fields`
 * server. Data yang sudah diubah Verifikator lain sejak halaman dibuka ditolak server (`3504`) dan ditawarkan muat
 * ulang. Isian tidak pernah dicatat ke console.
 */
export function FormUbahRekanan({ csrfToken, partnerId, klien }: FormUbahRekananProps) {
  const api = useMemo(() => klien ?? buatKlienPendaftaranRekanan(csrfToken), [klien, csrfToken]);
  const router = useRouter();
  const ringkasan = useRef<HTMLDivElement>(null);
  const [d, setD] = useState<DetailPendaftaran | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [awal, setAwal] = useState<IsianDataRekanan | null>(null);
  const [isian, setIsian] = useState<IsianDataRekanan | null>(null);
  const [gi, setGi] = useState<GalatIsianForm>({});
  const [info, setInfo] = useState<Pemberitahuan>(null);
  const [sibuk, setSibuk] = useState(false);
  /** Dialog konfirmasi kembali ke verifikasi (rekanan Aktif, KEPUTUSAN-1832). */
  const [konfirmasi, setKonfirmasi] = useState(false);

  const muat = useCallback(async () => {
    setGalatMuat(null);
    const h = await api.detail(partnerId);
    if (!h.ok) {
      setGalatMuat(h);
      return;
    }
    const x = isianDariDetail(h.data);
    setD(h.data);
    setAwal(x);
    setIsian(x);
    setGi({});
  }, [api, partnerId]);
  useEffect(() => {
    void muat();
  }, [muat]);

  const ubah = <K extends keyof IsianDataRekanan>(k: K, v: IsianDataRekanan[K]) => {
    setIsian((l) => (l === null ? l : { ...l, [k]: v }));
    setGi((l) => Object.fromEntries(Object.entries(l).filter(([kunci]) => kunci !== k)));
    setInfo((l) => (l?.jenis === "sama" ? null : l));
  };

  const disetujui = d === null ? 0 : d.license_documents.filter((x) => x.review_status === "approved").length;
  const verifikasiUlang = d !== null && awal !== null && isian !== null && kembaliKeVerifikasi(d.reverification_fields, awal, isian);

  /** Periksa isian; bila perubahan mengembalikan rekanan ke verifikasi, minta konfirmasi dulu. */
  const ajukan = () => {
    if (sibuk || d === null || awal === null || isian === null) return;
    setInfo(null);
    const g = validasiDataRekanan(isian);
    setGi(g);
    if (Object.keys(g).length > 0) {
      ringkasan.current?.focus();
      return;
    }
    if (tanpaPerubahan(awal, isian)) {
      setInfo({ jenis: "sama" });
      ringkasan.current?.focus();
      return;
    }
    if (verifikasiUlang) {
      setKonfirmasi(true);
      return;
    }
    void kirim(false);
  };

  const kirim = async (konfirmasiVerifikasiUlang: boolean) => {
    if (sibuk || d === null || awal === null || isian === null) return;
    if (isian.partner_type === "" || isian.system_source === "") return;
    const periksaUlang = disetujui > 0 && identitasBerubah(awal, isian);
    setSibuk(true);
    const t = (v: string) => (v.trim() === "" ? null : v.trim());
    const h = await api.ubah(partnerId, {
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
      data_version: d.data_version,
      ...(konfirmasiVerifikasiUlang ? { konfirmasiVerifikasiUlang: true } : {}),
    });
    setSibuk(false);
    setKonfirmasi(false);
    if (h.ok) {
      const kembali = h.data.lifecycle_status === "pending_verification" && konfirmasiVerifikasiUlang;
      router.push(`/pendaftaran-rekanan/${partnerId}?diubah=1${periksaUlang ? "&periksa_ulang=1" : ""}${kembali ? "&verifikasi_ulang=1" : ""}`);
      return;
    }
    const dariServer: Record<string, string> = {};
    for (const e of h.isian) dariServer[e.field] = e.message;
    setGi(dariServer);
    setInfo({ jenis: "galat", g: h });
    ringkasan.current?.focus();
  };

  const remah = (
    <>
      <Link href="/pendaftaran-rekanan" prefetch={false}>
        Pendaftaran rekanan
      </Link>
      <Icon name="chevron_right" size={16} />
      {d === null ? (
        <span>Detail rekanan</span>
      ) : (
        <Link href={`/pendaftaran-rekanan/${partnerId}`} prefetch={false}>
          {d.display_name}
        </Link>
      )}
    </>
  );

  if (d === null || awal === null || isian === null) {
    return (
      <Halaman judul="Ubah data rekanan" remah={remah}>
        {galatMuat === null ? (
          <Card loading aria-label="Memuat data rekanan" />
        ) : (
          <Alert variant="danger" title="Data rekanan gagal dimuat">
            <PesanGalat galat={galatMuat} />
          </Alert>
        )}
      </Halaman>
    );
  }

  const st = statusRekanan(d.lifecycle_status);
  const sub = (
    <>
      <Badge tone={st.tone}>{st.label}</Badge>
      <span>{labelJenis(d.partner_type)}</span>
    </>
  );

  if (d.editable_fields.length === 0) {
    return (
      <Halaman judul="Ubah data rekanan" remah={remah} sub={sub}>
        <Alert variant="info" title="Data rekanan tidak dapat diubah">
          Data hanya dapat diubah selama rekanan Menunggu verifikasi atau Aktif. Rekanan ini berstatus {st.label}.
        </Alert>
        <div>
          <Link className="rs-btn rs-btn--secondary" href={`/pendaftaran-rekanan/${partnerId}`} prefetch={false}>
            Kembali ke detail rekanan
          </Link>
        </div>
      </Halaman>
    );
  }

  const terkunci = kolomTerkunci(d.editable_fields);
  const aktif = d.lifecycle_status === "active";
  const pernahAktif = !aktif && d.reverification_requested_at !== null && d.reverification_requested_at !== undefined;
  const jumlahGalat = Object.keys(gi).length;
  const berubah = info?.jenis === "galat" && info.g.kode === RC.dataRekananBerubah;
  const dokumenKembali = disetujui > 0 && identitasBerubah(awal, isian);
  const akanDiperiksaUlang = !aktif && dokumenKembali;
  const kembalikanIdentitas = () => {
    setIsian((l) => (l === null ? l : { ...l, legal_name: awal.legal_name, partner_type: awal.partner_type, also_outlet: awal.also_outlet }));
    setGi((l) => Object.fromEntries(Object.entries(l).filter(([k]) => !["legal_name", "partner_type", "also_outlet"].includes(k))));
  };

  /** Akibat kembali ke verifikasi, sama di peringatan formulir dan dialog konfirmasi. */
  const akibat = (
    <ul className="bo-daftar">
      <li>Status menjadi Menunggu verifikasi; rekanan tidak tampil untuk pesanan baru pasien dan perusahaan sampai diverifikasi ulang.</li>
      <li>
        {dokumenKembali
          ? `${String(disetujui)} dokumen izin yang sudah disetujui kembali ke Menunggu pemeriksaan dan perlu dicocokkan dengan data baru.`
          : "Dokumen izin tetap disetujui; Verifikator tetap perlu memverifikasi ulang rekanan."}
      </li>
      <li>Pesanan dan jadwal yang sudah ada tetap berjalan. Layanan, harga, rekening, dan integrasi tidak berubah.</li>
    </ul>
  );

  const catatanAktif = !aktif ? null : verifikasiUlang ? (
    <Alert variant="warning" title="Rekanan akan kembali ke Menunggu verifikasi">
      {akibat}
      <div>
        <Button variant="secondary" type="button" onClick={kembalikanIdentitas}>
          Kembalikan nama badan dan jenis
        </Button>
      </div>
    </Alert>
  ) : (
    <Alert variant="info" title="Nama badan usaha dan jenis rekanan memerlukan verifikasi ulang">
      Mengubah salah satunya mengembalikan rekanan ke Menunggu verifikasi dan menghentikan pesanan baru sampai rekanan diverifikasi ulang. Nama
      tampil, alamat, dan zona waktu dapat diubah tanpa verifikasi ulang.
    </Alert>
  );
  const catatanIdentitas = aktif ? catatanAktif :
    disetujui === 0 ? null : akanDiperiksaUlang ? (
      <Alert variant="warning" title={`${String(disetujui)} dokumen izin akan kembali ke Menunggu pemeriksaan`}>
        Nama badan usaha atau jenis rekanan berubah. Setelah disimpan, persetujuan dokumen dibatalkan dan dokumen perlu diperiksa ulang terhadap
        data baru sebelum rekanan dapat diverifikasi.
      </Alert>
    ) : (
      <Alert variant="info" title={`${String(disetujui)} dokumen izin sudah disetujui`}>
        Bila nama badan usaha atau jenis rekanan diubah, persetujuan dokumen dibatalkan dan dokumen kembali ke Menunggu pemeriksaan untuk
        dicocokkan ulang dengan data baru. Nama tampil, alamat, dan zona waktu tidak memengaruhi dokumen.
      </Alert>
    );
  const catatanZona =
    aktif && isian.time_zone !== awal.time_zone ? (
      <Alert variant="info" title="Zona waktu berubah">
        Jadwal yang sudah dibuat tetap memakai zona waktu saat dijadwalkan. Zona waktu baru berlaku untuk jadwal yang dibuat sesudah perubahan ini.
      </Alert>
    ) : null;

  return (
    <Halaman
      judul="Ubah data rekanan"
      remah={remah}
      sub={sub}
      bantu={
        aktif
          ? "Rekanan Aktif: perubahan tercatat di audit log. Rekening penerima tidak berubah di sini."
          : "Perbaiki data pendaftaran sebelum rekanan diverifikasi. Rekening penerima tidak berubah di sini."
      }
    >
      <form
        className="bo-form bo-form-rekanan"
        noValidate
        aria-label="Formulir ubah data rekanan"
        onSubmit={(e) => {
          e.preventDefault();
          ajukan();
        }}
      >
        <div ref={ringkasan} tabIndex={-1} className="bo-fokus-ringkas">
          {info?.jenis === "galat" ? (
            <Alert variant="danger" title={berubah ? "Data rekanan sudah berubah" : "Perubahan belum tersimpan"}>
              <div>
                <PesanGalat galat={info.g} />
              </div>
              {berubah ? (
                <div>
                  <Button variant="secondary" type="button" onClick={() => void muat().then(() => { setInfo(null); })}>
                    Muat data terbaru
                  </Button>
                </div>
              ) : null}
            </Alert>
          ) : null}
          {info?.jenis === "sama" ? (
            <Alert variant="info" title="Belum ada perubahan">
              Ubah sedikitnya satu isian, atau kembali ke detail rekanan.
            </Alert>
          ) : null}
          {info === null && jumlahGalat > 0 ? (
            <Alert variant="danger" title="Periksa isian yang ditandai">
              {`${String(jumlahGalat)} isian perlu diperbaiki sebelum disimpan.`}
            </Alert>
          ) : null}
        </div>

        {pernahAktif ? (
          <Alert variant="info" title="Verifikasi ulang rekanan yang pernah Aktif">
            Data dapat diperbaiki sebelum rekanan diverifikasi ulang. Sumber sistem tidak dapat diubah karena integrasi dan pesanannya sudah
            berjalan.
          </Alert>
        ) : null}

        <BagianDataRekanan
          isian={isian}
          galat={gi}
          ubah={ubah}
          idAwalan="ubah"
          terkunci={terkunci}
          catatanIdentitas={catatanIdentitas}
          catatanZona={catatanZona}
        />

        <div className="bo-tombol-baris">
          <Link className="rs-btn rs-btn--secondary" href={`/pendaftaran-rekanan/${partnerId}`} prefetch={false}>
            Batal
          </Link>
          <Button type="submit" loading={sibuk && !konfirmasi} loadingLabel="Menyimpan...">
            Simpan perubahan
          </Button>
        </div>
      </form>

      <Dialog
        open={konfirmasi}
        role="alertdialog"
        title="Kembalikan rekanan ke verifikasi?"
        description={`Nama badan usaha atau jenis ${d.display_name} berubah. Rekanan perlu diverifikasi ulang sebelum Aktif kembali.`}
        dismissible={!sibuk}
        onClose={() => { setKonfirmasi(false); }}
        actions={
          <>
            <Button variant="secondary" type="button" disabled={sibuk} onClick={() => { setKonfirmasi(false); }}>
              Batal
            </Button>
            <Button type="button" loading={sibuk} loadingLabel="Menyimpan..." onClick={() => void kirim(true)}>
              Simpan dan verifikasi ulang
            </Button>
          </>
        }
      >
        {akibat}
      </Dialog>
    </Halaman>
  );
}

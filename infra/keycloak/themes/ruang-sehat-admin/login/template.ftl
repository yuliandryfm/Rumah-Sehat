<#-- Turunan template.ftl keycloak.v2 26.8.2 untuk tema ruang-sehat-admin (CR-055 paket 2, Back Office arah 4 hijau
     "Cakrawala", KEPUTUSAN-1576; rancangan docs/design/backoffice-2026-12/arah-4-hijau/, layar #masuk).
     <head> SAMA PERSIS dengan bawaan: skrip modul passwordVisibility dan authChecker serta blok sebaris bawaan tidak
     diubah, dan tema tidak menambah skrip sebaris; CSP Keycloak tetap bawaan. Perubahan hanya di <body>:
     1. Semua halaman alur realm `admin` (masuk, kode autentikator, kode pemulihan, pendaftaran TOTP, Lupa password,
        ubah password, info, galat) memakai satu tata letak: pita hijau penuh dengan garis arus dan watermark logo
        putih, baris merek (logo, "Ruang Sehat", pil BACK OFFICE, "Khusus staf internal"), kartu tengah berstrip
        "Back Office · Staf internal", lalu kalimat untuk HR perusahaan di bawah kartu.
     2. Parameter `rsLangkah` (0 = tanpa penanda langkah, 1 = langkah password, 2 = langkah kode autentikator) dan
        bagian bersarang tambahan "rsIntro" (kalimat di bawah judul) dan "rsCatatan" (catatan keamanan di kaki kartu).
        Templat yang tidak memanggilnya (warisan tema ruang-sehat dan keycloak.v2) tidak terpengaruh.
     3. Nama pengguna yang sedang masuk tampil sebagai kotak akun dengan tautan "Ganti" (tautan biasa ke
        url.loginRestartFlowUrl, bukan onclick). "Pakai cara lain" berupa tombol kirim formulir, bukan tautan javascript:.
     4. Pesan halaman satu blok berkelas kc-feedback-text (role alert untuk galat, status untuk lainnya).
     Id yang dipakai test dan E2E dijaga: kc-header-wrapper, kc-page-title, kc-attempted-username, reset-login,
     kc-select-try-another-way-form, try-another-way, kc-info. -->
<#import "footer.ftl" as loginFooter>
<#import "theme-resources.ftl" as themeResourceTags>
<#import "rs-ikon.ftl" as ikon>

<#macro registrationLayout bodyClass="" displayInfo=false displayMessage=true displayRequiredFields=false rsLangkah=0>
<!DOCTYPE html>
<html class="${properties.kcHtmlClass!}" lang="${lang}"<#if realm.internationalizationEnabled> dir="${(locale.rtl)?then('rtl','ltr')}"</#if>>

<head>
    <meta charset="utf-8">
    <meta http-equiv="Content-Type" content="text/html; charset=UTF-8" />
    <meta name="color-scheme" content="light${darkMode?then(' dark', '')}">
    <meta name="viewport" content="width=device-width, initial-scale=1">

    <#if properties.meta?has_content>
        <#list properties.meta?split(' ') as meta>
            <meta name="${meta?split('==')[0]}" content="${meta?split('==')[1]}"/>
        </#list>
    </#if>
    <title>${title!}</title>
    <#if themeResources?? && themeResources.favicons?has_content>
        <@themeResourceTags.renderFavicons themeResources.favicons url.resourcesPath />
    <#else>
        <link rel="icon" href="${url.resourcesPath}/img/favicon.ico" />
    </#if>
    <#if themeResources?? && themeResources.stylesCommon?has_content>
        <@themeResourceTags.renderStyles themeResources.stylesCommon url.resourcesCommonPath />
    <#elseif properties.stylesCommon?has_content>
        <#list properties.stylesCommon?split(' ') as style>
            <link href="${url.resourcesCommonPath}/${style}" rel="stylesheet" />
        </#list>
    </#if>
    <#if themeResources?? && themeResources.styles?has_content>
        <@themeResourceTags.renderStyles themeResources.styles url.resourcesPath />
    <#elseif properties.styles?has_content>
        <#list properties.styles?split(' ') as style>
            <link href="${url.resourcesPath}/${style}" rel="stylesheet" />
        </#list>
    </#if>
    <script type="importmap">
        {
            "imports": {
                "rfc4648": "${url.resourcesCommonPath}/vendor/rfc4648/rfc4648.js"
            }
        }
    </script>
    <#if darkMode>
      <script type="module" async blocking="render">
          <#outputformat "JavaScript">
          const DARK_MODE_CLASS = ${properties.kcDarkModeClass?c};
          const mediaQuery = window.matchMedia("(prefers-color-scheme: dark)");

          updateDarkMode(mediaQuery.matches);
          mediaQuery.addEventListener("change", (event) => updateDarkMode(event.matches));

          function updateDarkMode(isEnabled) {
            const { classList } = document.documentElement;

            if (isEnabled) {
              classList.add(DARK_MODE_CLASS);
            } else {
              classList.remove(DARK_MODE_CLASS);
            }
          }
          </#outputformat>
      </script>
    </#if>
    <#if themeResources?? && themeResources.scripts?has_content>
        <@themeResourceTags.renderScripts themeResources.scripts url.resourcesPath "text/javascript" />
    <#elseif properties.scripts?has_content>
        <#list properties.scripts?split(' ') as script>
            <script src="${url.resourcesPath}/${script}" type="text/javascript"></script>
        </#list>
    </#if>
    <#if scripts??>
        <#list scripts as script>
            <script src="${script}" type="text/javascript"></script>
        </#list>
    </#if>
    <script type="module" src="${url.resourcesPath}/js/passwordVisibility.js"></script>
    <script type="module">
        <#outputformat "JavaScript">
        import { startSessionPolling } from ${(url.resourcesPath + "/js/authChecker.js")?c};

        startSessionPolling(
            ${url.ssoLoginInOtherTabsUrl?c}
        );
        </#outputformat>
    </script>
    <script type="module">
        document.addEventListener("click", (event) => {
            const link = event.target.closest("a[data-once-link]");

            if (!link) {
                return;
            }

            if (link.getAttribute("aria-disabled") === "true") {
                event.preventDefault();
                return;
            }

            const { disabledClass } = link.dataset;

            if (disabledClass) {
                link.classList.add(...disabledClass.trim().split(/\s+/));
            }

            link.setAttribute("role", "link");
            link.setAttribute("aria-disabled", "true");
        });
    </script>
    <#if authenticationSession??>
        <script type="module">
             <#outputformat "JavaScript">
            import { checkAuthSession } from ${(url.resourcesPath + "/js/authChecker.js")?c};

            checkAuthSession(
                ${authenticationSession.authSessionIdHash?c}
            );
            </#outputformat>
        </script>
    </#if>
    <script>
      // Workaround for https://bugzilla.mozilla.org/show_bug.cgi?id=1404468
      const isFirefox = true;
    </script>
</head>

<body id="keycloak-bg" class="${properties.kcBodyClass!} rs-bo" data-page-id="login-${pageId}">
<div class="rs-bo-masuk">
  <svg class="rs-bo-arus" viewBox="0 0 1440 360" preserveAspectRatio="none" aria-hidden="true" focusable="false"><path d="M-20 300 C 300 220, 520 330, 820 230 S 1260 120, 1460 170" opacity=".22"/><path d="M-20 330 C 320 260, 560 360, 860 262 S 1280 160, 1460 210" opacity=".14"/><path d="M-20 270 C 280 190, 500 300, 780 196 S 1240 80, 1460 128" opacity=".1"/><path d="M600 -10 C 760 60, 980 40, 1460 90" opacity=".12"/></svg>
  <#-- Watermark logo Ruang Sehat (KEPUTUSAN-1576): siluet rumah + daun satu warna, jalur sama dengan JALUR_LOGO
       web/packages/ui/src/Logo.tsx (tanpa urat daun); dekoratif, tepat satu per halaman. -->
  <div class="rs-watermark rs-watermark--gelap" aria-hidden="true" data-watermark=""><svg viewBox="0 0 64 64" focusable="false"><path d="M32 6C29.8 6 27.7 6.7 26 8L13.5 17.5C11.3 19.2 10 21.8 10 24.6V48C10 51.3 12.7 54 16 54H33.5C30.2 51.5 28.5 47.4 29 43H20V26.2C20 24.6 20.8 23.1 22.1 22.1L29.6 16.4C31 15.3 33 15.3 34.4 16.4L41.9 22.1C43.2 23.1 44 24.6 44 26.2V31.5C47.7 28.6 51.4 26.8 54 26.2V24.6C54 21.8 52.7 19.2 50.5 17.5L38 8C36.3 6.7 34.2 6 32 6Z"/><path d="M55.5 28.5C44.5 29 35.5 36.2 33.8 46.8C33.3 49.8 33.7 52.5 34.6 54.5C38.5 54.8 43.2 53.7 47.3 50.6C53.2 46.1 56.2 38.2 55.5 28.5Z"/></svg></div>
  <header class="rs-bo-navrow">
    <span class="rs-bo-merek">
      <span class="rs-bo-logo"><img src="${url.resourcesPath}/img/logo.svg?v=ef46de2b41" alt="" width="24" height="24"></span>
      <span id="kc-header-wrapper" class="rs-bo-merek__nama">${msg("rsNamaMerek")}</span>
    </span>
    <span class="rs-bo-label">${msg("rsLabelBackOffice")}</span>
    <span class="rs-bo-khusus"><@ikon.garis name="gembok" />${msg("rsKhususStaf")}</span>
  </header>
  <main class="rs-bo-tengah">
    <div class="rs-bo-kolom">
      <section class="rs-bo-kartu" aria-labelledby="kc-page-title">
        <div class="rs-bo-strip"><@ikon.garis name="perisai" />${msg("rsStripKartu")}</div>
        <div class="rs-bo-isi">
          <#if rsLangkah gt 0>
            <ol class="rs-bo-langkah" aria-label="${msg("rsLangkahLabel")}">
              <li class="rs-bo-langkah__butir<#if rsLangkah == 1> rs-bo-langkah__butir--kini<#else> rs-bo-langkah__butir--selesai</#if>"<#if rsLangkah == 1> aria-current="step"</#if>>
                <span class="rs-bo-langkah__tanda" aria-hidden="true"><#if rsLangkah gt 1><@ikon.garis name="centang" /><#else>1</#if></span>
                <span>${msg("rsLangkahPassword")}<#if rsLangkah gt 1><span class="rs-sr"> (${msg("rsLangkahSelesai")})</span></#if></span>
              </li>
              <li class="rs-bo-langkah__garis" aria-hidden="true"></li>
              <li class="rs-bo-langkah__butir<#if rsLangkah == 2> rs-bo-langkah__butir--kini</#if>"<#if rsLangkah == 2> aria-current="step"</#if>>
                <span class="rs-bo-langkah__tanda" aria-hidden="true">2</span>
                <span>${msg("rsLangkahKode")}</span>
              </li>
            </ol>
          </#if>
          <div class="rs-bo-kepala">
            <h1 id="kc-page-title" class="rs-bo-judul"><#nested "header"></h1>
            <#nested "rsIntro">
          </div>

          <#if auth?has_content && auth.showUsername() && !auth.showResetCredentials()>
            <#nested "show-username">
            <div class="rs-bo-akun">
              <@ikon.garis name="surat" />
              <span id="kc-attempted-username" class="rs-bo-akun__email">${auth.attemptedUsername}</span>
              <a id="reset-login" class="rs-bo-akun__ganti" href="${url.loginRestartFlowUrl}" aria-label="${msg("rsGantiAkunLabel")}">${msg("rsGantiAkun")}</a>
            </div>
          </#if>

          <#-- App-initiated actions should not see warning messages about the need to complete the action during login. -->
          <#if displayMessage && message?has_content && (message.type != 'warning' || !isAppInitiatedAction??)>
            <div id="kc-pesan" class="rs-bo-umpan rs-bo-umpan--${(message.type = 'error')?then('galat', message.type)}" role="${(message.type = 'error')?then('alert', 'status')}">
              <p class="kc-feedback-text">${kcSanitize(message.summary)?no_esc}</p>
            </div>
          </#if>

          <#nested "form">

          <#if auth?has_content && auth.showTryAnotherWayLink()>
            <form id="kc-select-try-another-way-form" class="rs-bo-cara-lain" action="${url.loginAction}" method="post" novalidate="novalidate">
              <input type="hidden" name="tryAnotherWay" value="on"/>
              <button id="try-another-way" type="submit" class="rs-bo-tombol rs-bo-tombol--teks">${msg("doTryAnotherWay")}</button>
            </form>
          </#if>

          <#if switchOrganizationEnabled?? && switchOrganizationEnabled>
            <form id="kc-switch-organization-form" action="${url.loginAction}" method="post" novalidate="novalidate">
              <input type="hidden" name="switchOrganization" value="true"/>
              <button id="switch-organization" type="submit" class="rs-bo-tombol rs-bo-tombol--teks">${msg("doSwitchOrganization")}</button>
            </form>
          </#if>

          <#nested "socialProviders">

          <#if displayInfo>
            <div id="kc-info" class="rs-bo-info">
              <div id="kc-info-wrapper"><#nested "info"></div>
            </div>
          </#if>

          <#nested "rsCatatan">
          <@loginFooter.content/>
        </div>
      </section>
      <p class="rs-bo-bawah">${msg("rsBukanHr")} <b>${msg("rsMemberAreaHr")}</b> ${msg("rsBukanHrLanjut")}</p>
    </div>
  </main>
</div>
</body>
</html>
</#macro>

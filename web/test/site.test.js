import { describe, expect, test } from "bun:test";
import { readFileSync, existsSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(import.meta.dir, "..");
const html = readFileSync(join(ROOT, "index.html"), "utf8");
const css = readFileSync(join(ROOT, "styles.css"), "utf8");
const app = readFileSync(join(ROOT, "app.js"), "utf8");

describe("integridad del sitio", () => {
  test("los IDs del documento son unicos y estan los interactivos requeridos", () => {
    const ids = [...html.matchAll(/\sid="([^"]+)"/g)].map((match) => match[1]);
    const unique = new Set(ids);
    expect(unique.size).toBe(ids.length);
    for (const required of [
      "noise-toggle",
      "menu-toggle",
      "main-nav",
      "widget-stage",
      "snap-toggle",
      "reset-layout",
      "platform-panel",
      "copy-commands",
    ]) {
      expect(unique.has(required)).toBe(true);
    }
  });

  test("todos los recursos locales referenciados existen", () => {
    const refs = [
      ...html.matchAll(/(?:href|src)="\.\/([^"]+)"/g),
      ...css.matchAll(/url\("\.\/([^"]+)"\)/g),
      ...app.matchAll(/from\s+"\.\/([^"]+)"/g),
    ].map((match) => match[1]);
    expect(refs.length).toBeGreaterThan(0);
    for (const ref of refs) {
      expect(existsSync(join(ROOT, ref)), ref).toBe(true);
    }
  });

  test("no se dependen fuentes ni estilos remotos", () => {
    expect(html).not.toContain("fonts.googleapis.com");
    expect(html).not.toContain("fonts.gstatic.com");
    expect(html).not.toContain("<link rel=\"preconnect\"");
    expect(css).not.toMatch(/@import/);
  });

  test("reglas esteticas: sin radios, blur, vidrio ni degradados", () => {
    expect(css).not.toMatch(/border-radius\s*:(?!\s*0(?:[;\s}]|$))/);
    expect(css).not.toContain("backdrop-filter");
    expect(css).not.toContain("filter: blur");
    expect(css).not.toContain("linear-gradient");
    expect(css).not.toContain("radial-gradient");
    expect(css).not.toContain("conic-gradient");
    expect(css).not.toContain("rounded");
  });

  test("el interruptor de tramado/ruido esta visible y cableado", () => {
    expect(html).toContain('id="noise-toggle"');
    expect(html).toContain("TRAMA/RUIDO: ON");
    expect(html).toContain('class="noise-layer"');
    expect(app).toContain('getElementById("noise-toggle")');
    expect(app).toContain('classList.toggle("noise-on"');
    expect(css).toContain("body.noise-on");
  });

  test("la pagina usa tipografias pixel locales", () => {
    expect(css).toContain('src: url("./fonts/press-start-2p.woff2")');
    expect(css).toContain('src: url("./fonts/vt323.woff2")');
    expect(existsSync(join(ROOT, "fonts/OFL-PressStart2P.txt"))).toBe(true);
    expect(existsSync(join(ROOT, "fonts/OFL-VT323.txt"))).toBe(true);
  });

  test("la imagen social existe y esta declarada en Open Graph y Twitter", () => {
    expect(html).toContain('<meta property="og:image" content="https://liucast.lol/og-image.png">');
    expect(html).toContain('<meta name="twitter:image" content="https://liucast.lol/og-image.png">');
    expect(html).toContain('<link rel="canonical" href="https://liucast.lol/">');
    const image = readFileSync(join(ROOT, "og-image.png"));
    // PNG signature + IHDR width/height (1280x400, big-endian)
    expect(image.subarray(1, 4).toString("ascii")).toBe("PNG");
    expect(image.readUInt32BE(16)).toBe(1280);
    expect(image.readUInt32BE(20)).toBe(400);
  });
});

describe("readme del repositorio", () => {
  test("enlaza banner, insignias y descargas existentes", () => {
    const readmePath = join(ROOT, "..", "README.md");
    const readme = readFileSync(readmePath, "utf8");
    for (const ref of ["docs/banner.svg", "docs/badges.svg"]) {
      expect(readme).toContain(ref);
      expect(existsSync(join(ROOT, "..", ref)), ref).toBe(true);
    }
    for (const file of [
      "liucast_0.2.0_amd64.deb",
      "liucast_0.2.0_arm64.deb",
      "liucast_0.2.0_windows_x64.exe",
      "liucast_0.2.0_windows_arm64.exe",
      "SHA256SUMS.txt",
    ]) {
      expect(readme).toContain(`releases/download/v0.2.0/${file}`);
    }
    expect(readme).not.toContain("../HANDOFF_OPT.md");
    expect(readme).not.toMatch(/se conserva en `legacy\/`/);
  });
});

describe("modelo de plataformas", () => {
  test("expone Linux, Windows y macOS con estados verificados", async () => {
    const { PLATFORMS } = await import("../app.js");
    expect(Object.keys(PLATFORMS).sort()).toEqual(["linux", "macos", "windows"]);
    expect(PLATFORMS.linux.x64.kind).toBe("live");
    expect(PLATFORMS.linux.arm.kind).toBe("build");
    expect(PLATFORMS.windows.x64.kind).toBe("build");
    expect(PLATFORMS.macos.x64.kind).toBe("pending");
  });

  test("cada plataforma declara sus descargas disponibles", async () => {
    const { DOWNLOADS, PLATFORMS } = await import("../app.js");
    expect(PLATFORMS.linux.downloads).toEqual(["linux_x64", "linux_arm64"]);
    expect(PLATFORMS.windows.downloads).toEqual(["windows_x64", "windows_arm64"]);
    expect(PLATFORMS.macos.downloads).toEqual([]);
    for (const platform of Object.values(PLATFORMS)) {
      for (const id of platform.downloads) {
        expect(DOWNLOADS[id]).toBeDefined();
        expect(DOWNLOADS[id].url).toMatch(/^https:\/\/github\.com\/AmeliaDi\/liucast\/releases\/download\/v0\.2\.0\//);
      }
    }
  });
});

describe("descargas", () => {
  test("el sitio enlaza los cuatro paquetes del release y sus checksums", async () => {
    const { DOWNLOADS } = await import("../app.js");
    const expected = [
      "liucast_0.2.0_amd64.deb",
      "liucast_0.2.0_arm64.deb",
      "liucast_0.2.0_windows_x64.exe",
      "liucast_0.2.0_windows_arm64.exe",
      "SHA256SUMS.txt",
    ];
    for (const file of expected) {
      expect(html).toContain(`releases/download/v0.2.0/${file}`);
      expect(html).toContain(`download="${file}"`);
    }
    for (const item of Object.values(DOWNLOADS)) {
      expect(html).toContain(item.url);
    }
  });

  test("la seccion de descargas y el ancla del menu existen", () => {
    expect(html).toContain('id="descargas"');
    expect(html).toContain('href="#descargas"');
    expect(html).toContain('id="platform-downloads"');
    expect(css).toContain(".download-grid");
    expect(app).toContain('getElementById("platform-downloads")');
  });
});

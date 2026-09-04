import { ConfigResolver } from "../config/resolver.js";
import { SodaError } from "../errors.js";

export const GRITS_PACKAGE_SPECIFIER = "@supermem613/grits";

export interface GritsModule {
  readonly git: object;
  readonly resolvedUrl?: string;
}

export interface GritsLoaderOptions {
  homeDir: string;
  importModule?: (specifier: string) => Promise<GritsModule>;
}

function isMissingGritsPackage(cause: unknown): boolean {
  return cause instanceof Error &&
    "code" in cause &&
    cause.code === "ERR_MODULE_NOT_FOUND" &&
    (
      cause.message.includes(`Cannot find package '${GRITS_PACKAGE_SPECIFIER}'`) ||
      cause.message.includes(`Cannot find package "${GRITS_PACKAGE_SPECIFIER}"`)
    );
}

export async function loadConfiguredGrits(opts: GritsLoaderOptions): Promise<GritsModule | null> {
  const enabled = new ConfigResolver({ homeDir: opts.homeDir }).resolve("grits.enabled")?.value === "true";
  if (!enabled) {
    return null;
  }

  try {
    const importModule = opts.importModule ??
      ((specifier: string): Promise<GritsModule> =>
        /* SAFETY: @supermem613/grits owns this published module contract. */
        import(specifier) as Promise<GritsModule>);
    const loaded = await importModule(GRITS_PACKAGE_SPECIFIER);
    let resolvedUrl: string | undefined;
    try {
      resolvedUrl = import.meta.resolve(GRITS_PACKAGE_SPECIFIER);
    } catch {
      resolvedUrl = loaded.resolvedUrl;
    }
    return { git: loaded.git, resolvedUrl: loaded.resolvedUrl ?? resolvedUrl };
  } catch (cause) {
    if (!isMissingGritsPackage(cause)) {
      throw cause;
    }
    throw new SodaError({
      sdMessage: `soda: grits is enabled but ${GRITS_PACKAGE_SPECIFIER} could not be loaded.`,
      hint: `Install ${GRITS_PACKAGE_SPECIFIER} or set grits.enabled false in the profile config.`,
      cause,
    });
  }
}

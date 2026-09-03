import { ConfigResolver } from "../config/resolver.js";
import { SodaError } from "../errors.js";

export const GRITS_PACKAGE_SPECIFIER = "@supermem613/grits";

export interface GritsModule {
  readonly git: object;
}

export interface GritsLoaderOptions {
  homeDir: string;
  importModule?: (specifier: string) => Promise<GritsModule>;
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
    return await importModule(GRITS_PACKAGE_SPECIFIER);
  } catch (cause) {
    throw new SodaError({
      sdMessage: `soda: grits is enabled but ${GRITS_PACKAGE_SPECIFIER} could not be loaded.`,
      hint: `Install ${GRITS_PACKAGE_SPECIFIER} or set grits.enabled false in the profile config.`,
      cause,
    });
  }
}

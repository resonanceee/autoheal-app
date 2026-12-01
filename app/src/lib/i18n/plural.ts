/** CLDR plural forms a count needs in a language (Intl.PluralRules): English and Italian use one/other, Russian
 *  one/few/many/other. `#` in a form is the count, written the language's way. */
export type Forms = Partial<Record<Intl.LDMLPluralRule, string>> & { other: string };

export const plural = (locale: string) => {
  const rules = new Intl.PluralRules(locale);
  return (n: number, f: Forms) => (f[rules.select(n)] ?? f.other).replace("#", n.toLocaleString(locale));
};

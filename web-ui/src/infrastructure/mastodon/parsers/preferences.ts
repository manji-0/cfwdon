import * as v from "valibot";
import type { AccountPreferences } from "@/domain/settings/preferences";

export const parseAccountPreferences = v.pipe(
  v.object({
    "posting:default:visibility": v.string(),
    "posting:default:sensitive": v.boolean(),
    "posting:default:language": v.nullable(v.string()),
    "posting:default:quote_policy": v.string(),
    "reading:expand:media": v.string(),
    "reading:expand:spoilers": v.boolean(),
  }),
  v.transform(
    (value): AccountPreferences => ({
      defaultVisibility: value["posting:default:visibility"],
      defaultSensitive: value["posting:default:sensitive"],
      defaultLanguage: value["posting:default:language"],
      defaultQuotePolicy: value["posting:default:quote_policy"],
      expandMedia: value["reading:expand:media"],
      expandSpoilers: value["reading:expand:spoilers"],
    }),
  ),
);

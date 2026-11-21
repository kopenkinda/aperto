import type { Snapshot, WindowsPlace } from "@/model";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

const apps = { crossover: "CrossOver", sikarugir: "Sikarugir" } as const;
// Select values are strings, so a place is its app and name joined.
const key = (place: WindowsPlace) => `${place.app}:${place.name}`;

/** The CrossOver bottles and Sikarugir wrappers a Windows game can run in, under a first choice. */
export function WindowsPlacePicker({
  snapshot,
  value,
  empty,
  disabled,
  onChange,
}: {
  snapshot: Pick<Snapshot, "bottles" | "wrappers">;
  value: WindowsPlace | null;
  /** The label of the first choice, which picks no place. */
  empty: string;
  disabled?: boolean;
  onChange: (place: WindowsPlace | null) => void;
}) {
  const groups = [
    { app: "crossover" as const, names: snapshot.bottles ?? [] },
    { app: "sikarugir" as const, names: snapshot.wrappers },
  ].filter((group) => group.names.length);
  const places = groups.flatMap((group) => group.names.map((name) => ({ app: group.app, name })));
  return (
    <Select
      value={value && key(value)}
      disabled={disabled}
      onValueChange={(next) => onChange(places.find((place) => key(place) === next) ?? null)}
      items={[
        { value: null, label: empty },
        ...places.map((place) => ({
          value: key(place),
          label: `${apps[place.app]} · ${place.name}`,
        })),
      ]}
    >
      <SelectTrigger className="w-full">
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        <SelectItem value={null}>{empty}</SelectItem>
        {groups.map((group) => (
          <SelectGroup key={group.app}>
            <SelectLabel>{apps[group.app]}</SelectLabel>
            {group.names.map((name) => (
              <SelectItem key={name} value={key({ app: group.app, name })}>
                {name}
              </SelectItem>
            ))}
          </SelectGroup>
        ))}
      </SelectContent>
    </Select>
  );
}

/** Where the apps that run Windows games come from. */
export function WindowsHelp() {
  return (
    <>
      Windows games run through CrossOver in /Applications or a Sikarugir wrapper in
      ~/Applications/Sikarugir. Install Sikarugir Creator with{" "}
      <code>brew install --cask Sikarugir-App/sikarugir/sikarugir</code> and make a wrapper with it;
      sikarugir.com is not the project&rsquo;s site.
    </>
  );
}

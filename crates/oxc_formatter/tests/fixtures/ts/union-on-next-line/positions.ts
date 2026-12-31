// `unionOnNextLine` is the layout of Prettier 3.9: a union that does not fit moves to the next line as a whole,
// and its members only take a line each if it does not fit there.
type Alias = "primary" | "danger" | "warning" | "muted" | "success" | "information";
type TooLong = "primary" | "danger" | "warning" | "muted" | "success" | "information" | "highlighted-item";
type Short = "primary" | "danger";

interface Props {
  autoSelect?: "first" | "last" | "one" | ((item: OptionsItem[]) => OptionsItem) | false;
  wider?: "first" | "last" | "one" | "some" | "extra" | ((item: OptionsItem[]) => OptionsItem) | false;
}

const notice = vi.mocked(toast.error).mock.calls[0]?.[1] as { action?: () => void } | undefined;
const other = vi.mocked(toast.error).mock.calls[0]?.[1] satisfies { action?: () => void } | undefined;
const getSettings = (): NonNullable<Window["settingsAPI"]>["liveEditor"] | undefined => window.api;
let listener: ((data: { provider: string; token: string }) => Promise<void>) | null = null;

type Constraint<
  LongerLongerLongerLongerInnerType extends LongerLongerLongerLongerLongerLo | Other,
  Default = LongerLongerLongerLongerLongerLongerLongerLongerLongerLongerLo | Other | Third,
> = 1;

// In parentheses
type InArray = (LongerLongerLongerLongerLongerLonger | OtherLongerLongerLongerLongerLongerLon)[];
type InArrayTooLong = (LongerLongerLongerLongerLongerLonger | OtherLongerLongerLongerLongerLongerLonger | Third)[];
type InIntersection = (LongerLongerLongerLongerLonger | OtherLongerLongerLongerLonger) & { member: string };

// In a tuple, type arguments and a conditional type, which bring their own indentation
type InTuple = [LongerLongerLongerLongerLongerLonger | OtherLongerLongerLongerLongerLongerLon, Second];
type InArguments = Map<LongerLongerLongerLongerLongerLonger | OtherLongerLongerLongerLongerLongerLon, Second>;
type InConditional = Type extends LongerLongerLongerLongerLonger ? LongerLongerLonger | OtherLonger | Another : LongerLongerLonger | OtherLonger | Another | YetAnother | AndOneMore | AndThe;

// Comments
type MemberComment = /* c */ CrmOnlineRecordApiTypes.CustomerProjectDetailsResponse | null | void;
type OwnLineComment =
  // c
  "primary" | "danger" | "warning" | "muted" | "success" | "information" | "highlighted";
type CommentBehindMember =
  | "primary" // c
  | "danger";

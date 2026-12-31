// The part of `@types/react` that recorded cases use, so that `cargo test` needs no npm packages.
// Taken from DefinitelyTyped, see ../../LICENSE. If a case needs more, copy more from there.

export = React;
export as namespace React;

declare global {
  // Empty without the library `dom`
  interface HTMLElement {}
  interface HTMLAnchorElement extends HTMLElement {}
  interface HTMLButtonElement extends HTMLElement {}
  interface HTMLDivElement extends HTMLElement {}
  interface HTMLFormElement extends HTMLElement {}
  interface HTMLImageElement extends HTMLElement {}
  interface HTMLInputElement extends HTMLElement {}
  interface HTMLLIElement extends HTMLElement {}
  interface HTMLSpanElement extends HTMLElement {}
  interface HTMLTableElement extends HTMLElement {}
  interface HTMLTextAreaElement extends HTMLElement {}
  interface SVGSVGElement {}
}

declare namespace React {
  type Key = string | number | bigint;

  interface RefObject<T> {
    current: T;
  }
  interface MutableRefObject<T> {
    current: T;
  }
  type RefCallback<T> = {
    bivarianceHack(instance: T | null): void | (() => void | undefined);
  }['bivarianceHack'];
  type Ref<T> = RefCallback<T> | RefObject<T | null> | null;
  type LegacyRef<T> = Ref<T>;
  type ForwardedRef<T> = ((instance: T | null) => void) | MutableRefObject<T | null> | null;

  interface Attributes {
    key?: Key | null | undefined;
  }
  interface RefAttributes<T> extends Attributes {
    ref?: Ref<T> | undefined;
  }
  interface ClassAttributes<T> extends RefAttributes<T> {}

  type JSXElementConstructor<P> =
    | ((props: P) => ReactNode | Promise<ReactNode>)
    | (new (props: P, context: any) => Component<any, any>);
  type ElementType<
    P = any,
    Tag extends keyof JSX.IntrinsicElements = keyof JSX.IntrinsicElements,
  > = { [K in Tag]: P extends JSX.IntrinsicElements[K] ? K : never }[Tag] | ComponentType<P>;

  interface ReactElement<
    P = unknown,
    T extends string | JSXElementConstructor<any> = string | JSXElementConstructor<any>,
  > {
    type: T;
    props: P;
    key: string | null;
  }
  interface ReactPortal extends ReactElement {
    children: ReactNode;
  }
  type AwaitedReactNode =
    | ReactElement
    | string
    | number
    | bigint
    | Iterable<ReactNode>
    | ReactPortal
    | boolean
    | null
    | undefined;
  type ReactNode =
    | ReactElement
    | string
    | number
    | bigint
    | Iterable<ReactNode>
    | ReactPortal
    | boolean
    | null
    | undefined
    | Promise<AwaitedReactNode>;

  class Component<P = {}, S = {}> {
    constructor(props: P);
    render(): ReactNode;
    readonly props: Readonly<P>;
    state: Readonly<S>;
  }
  interface ComponentClass<P = {}> {
    new (props: P, context?: any): Component<P, any>;
    displayName?: string | undefined;
  }
  interface FunctionComponent<P = {}> {
    (props: P): ReactNode | Promise<ReactNode>;
    propTypes?: any;
    displayName?: string | undefined;
  }
  type FC<P = {}> = FunctionComponent<P>;
  type ComponentType<P = {}> = ComponentClass<P> | FunctionComponent<P>;

  interface ExoticComponent<P = {}> {
    (props: P): ReactNode;
    readonly $$typeof: symbol;
  }
  interface NamedExoticComponent<P = {}> extends ExoticComponent<P> {
    displayName?: string | undefined;
  }
  interface ForwardRefExoticComponent<P> extends NamedExoticComponent<P> {
    propTypes?: any;
  }
  interface ForwardRefRenderFunction<T, P = {}> {
    (props: P, ref: ForwardedRef<T>): ReactNode;
    displayName?: string | undefined;
  }

  type PropsWithoutRef<Props> = Props extends any
    ? 'ref' extends keyof Props
      ? Omit<Props, 'ref'>
      : Props
    : Props;
  type PropsWithRef<Props> = Props;
  type PropsWithChildren<P = unknown> = P & { children?: ReactNode | undefined };
  type ComponentProps<T extends keyof JSX.IntrinsicElements | JSXElementConstructor<any>> =
    T extends JSXElementConstructor<infer Props>
      ? Props
      : T extends keyof JSX.IntrinsicElements
        ? JSX.IntrinsicElements[T]
        : {};

  const Fragment: ExoticComponent<{ children?: ReactNode | undefined }>;
  function forwardRef<T, P = {}>(
    render: ForwardRefRenderFunction<T, PropsWithoutRef<P>>,
  ): ForwardRefExoticComponent<PropsWithoutRef<P> & RefAttributes<T>>;
  function useEffect(effect: () => void | (() => void), deps?: readonly unknown[]): void;
  function useRef<T>(initialValue: T): RefObject<T>;
  function useRef<T>(initialValue: T | null): RefObject<T | null>;
  function useRef<T>(initialValue: T | undefined): RefObject<T | undefined>;
  function useState<S>(
    initialState: S | (() => S),
  ): [S, (value: S | ((previous: S) => S)) => void];

  interface SyntheticEvent {
    preventDefault(): void;
  }
  type MouseEventHandler = { bivarianceHack(event: SyntheticEvent): void }['bivarianceHack'];

  interface DOMAttributes<T> {
    children?: ReactNode | undefined;
    onClick?: MouseEventHandler | undefined;
  }
  interface AriaAttributes {
    /**
     * Indicates an element's "grabbed" state in a drag-and-drop operation.
     * @deprecated in ARIA 1.1
     */
    'aria-grabbed'?: boolean | 'true' | 'false' | undefined;
  }
  interface HTMLAttributes<T> extends AriaAttributes, DOMAttributes<T> {
    className?: string | undefined;
    hidden?: boolean | undefined;
    id?: string | undefined;
    title?: string | undefined;
  }
  interface AnchorHTMLAttributes<T> extends HTMLAttributes<T> {
    href?: string | undefined;
  }
  interface ButtonHTMLAttributes<T> extends HTMLAttributes<T> {
    disabled?: boolean | undefined;
    type?: 'submit' | 'reset' | 'button' | undefined;
  }
  interface FormHTMLAttributes<T> extends HTMLAttributes<T> {
    action?: string | undefined;
  }
  interface ImgHTMLAttributes<T> extends HTMLAttributes<T> {
    alt?: string | undefined;
    src?: string | undefined;
  }
  interface InputHTMLAttributes<T> extends HTMLAttributes<T> {
    type?: string | undefined;
    value?: string | readonly string[] | number | undefined;
  }
  interface TableHTMLAttributes<T> extends HTMLAttributes<T> {
    width?: number | string | undefined;
  }
  interface TextareaHTMLAttributes<T> extends HTMLAttributes<T> {
    value?: string | readonly string[] | number | undefined;
  }
  interface SVGAttributes<T> extends AriaAttributes, DOMAttributes<T> {
    className?: string | undefined;
    height?: number | string | undefined;
    width?: number | string | undefined;
  }
  type DetailedHTMLProps<E extends HTMLAttributes<T>, T> = ClassAttributes<T> & E;
  interface SVGProps<T> extends SVGAttributes<T>, ClassAttributes<T> {}

  namespace JSX {
    interface Element extends React.ReactElement<any, any> {}
    interface ElementClass extends React.Component<any> {
      render(): React.ReactNode;
    }
    interface ElementAttributesProperty {
      props: {};
    }
    interface ElementChildrenAttribute {
      children: {};
    }
    interface IntrinsicAttributes extends React.Attributes {}
    interface IntrinsicClassAttributes<T> extends React.ClassAttributes<T> {}
    interface IntrinsicElements {
      a: DetailedHTMLProps<AnchorHTMLAttributes<HTMLAnchorElement>, HTMLAnchorElement>;
      button: DetailedHTMLProps<ButtonHTMLAttributes<HTMLButtonElement>, HTMLButtonElement>;
      div: DetailedHTMLProps<HTMLAttributes<HTMLDivElement>, HTMLDivElement>;
      form: DetailedHTMLProps<FormHTMLAttributes<HTMLFormElement>, HTMLFormElement>;
      img: DetailedHTMLProps<ImgHTMLAttributes<HTMLImageElement>, HTMLImageElement>;
      input: DetailedHTMLProps<InputHTMLAttributes<HTMLInputElement>, HTMLInputElement>;
      li: DetailedHTMLProps<HTMLAttributes<HTMLLIElement>, HTMLLIElement>;
      span: DetailedHTMLProps<HTMLAttributes<HTMLSpanElement>, HTMLSpanElement>;
      svg: SVGProps<SVGSVGElement>;
      table: DetailedHTMLProps<TableHTMLAttributes<HTMLTableElement>, HTMLTableElement>;
      textarea: DetailedHTMLProps<TextareaHTMLAttributes<HTMLTextAreaElement>, HTMLTextAreaElement>;
    }
  }
}

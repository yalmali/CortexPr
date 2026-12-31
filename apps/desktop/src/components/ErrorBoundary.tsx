import { Component, type ReactNode } from 'react';
import { normalizeError } from '../utils';
import { InlineError } from './ui';

interface Props {
  message: string;
  /** A new value clears the error, without drawing a healthy view again from zero. */
  resetKey: string;
  children: ReactNode;
}

/** Keeps the sidebar alive when one view cannot be drawn or loaded. */
export class ErrorBoundary extends Component<Props, { error: string | null }> {
  state = { error: null as string | null };

  static getDerivedStateFromError(err: unknown) {
    return { error: normalizeError(err) };
  }

  componentDidUpdate(prev: Props) {
    if (prev.resetKey !== this.props.resetKey && this.state.error !== null) this.setState({ error: null });
  }

  render() {
    if (this.state.error === null) return this.props.children;
    return (
      <div className="view">
        <InlineError
          message={`${this.props.message} ${this.state.error}`}
          onRetry={() => this.setState({ error: null })}
        />
      </div>
    );
  }
}

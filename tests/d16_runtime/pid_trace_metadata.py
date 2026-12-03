"""One globally outstanding original metadata command, including after timeout."""
from .pid_trace_host import Refusal


class Metadata:
    def _settle_metadata(self, deadline):
        role = self.metadata_role
        while role is not None:
            record = self.registry[role]
            self.waits()
            if self.clock() >= deadline:
                raise Refusal('metadata_deadline_original_retained')
            if record['wait'] is not None and all(record['eof'].values()):
                self.metadata_role = None
                return record
            if self.clock() >= deadline:
                raise Refusal('metadata_deadline_original_retained')
            self._pump(deadline)
        return None

    def metadata(self, argv, deadline, *, input_data=None):
        if input_data is not None and (not isinstance(input_data, bytes) or len(input_data) > 64):
            raise Refusal('metadata_input_cap')
        pinned = [tuple(value) for value in self.config.get('metadata_argv', ())]
        authorize = getattr(self.observer, 'authorize', None)
        if tuple(argv) not in pinned and not (authorize and authorize(argv, self)):
            raise Refusal('metadata_argv_not_pinned')
        if self.metadata_role is not None:
            # Even a command settled by this call consumes this sampling turn;
            # the original timed-out result cannot be replaced silently.
            self._settle_metadata(deadline)
            raise Refusal('previous_metadata_command_settled')
        if self.clock() >= deadline:
            raise Refusal('metadata_deadline')
        if self.metadata_serial >= 256:
            raise Refusal('metadata_command_cap')
        self.metadata_serial += 1
        role = 'metadata_'+str(self.metadata_serial)
        self.metadata_role = role
        try:
            self._start(role, tuple(argv), control=input_data is not None)
            if input_data is not None:
                stream = self.registry[role]['process'].stdin
                try:
                    self.set_blocking(stream.fileno(), False)
                    if self.writer(stream.fileno(), input_data) != len(input_data):
                        raise Refusal('metadata_partial_input')
                finally:
                    stream.close()
        except BaseException:
            if role not in self.registry:
                self.metadata_role = None
            elif input_data is not None:
                stream = self.registry[role]['process'].stdin
                if stream is not None:
                    stream.close()
            raise
        record = self._settle_metadata(deadline)
        if record['wait'] != 0 or self.loss or self.journal_failed:
            raise Refusal('metadata_status_or_capture')
        if self.raw[role+'_stderr']:
            raise Refusal('metadata_stderr')
        return bytes(self.raw[role+'_stdout'])
